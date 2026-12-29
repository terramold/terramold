//! Firmware of the Terramold adapter board.
//!
//! The board plugs into a machine's USB port (or its 3.3 V serial header)
//! and joins the workshop's Wi-Fi. It serves the machine's driver to the
//! Terramold agent on a computer in the same network, as described in the
//! `terramold-adapter` crate. All the logic that can be tested on a computer
//! lives there; this program adds the radio, the ports and the storage.
//!
//! First start: the board opens the network `Terramold-XXXX`. A phone that
//! joins it is shown one form to pick the workshop's Wi-Fi. Holding the
//! button while the board powers up forgets the Wi-Fi and the claim.

mod ports;
mod settings;

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use embedded_svc::http::Headers;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::gpio::{AnyIOPin, PinDriver, Pull};
use esp_idf_svc::hal::prelude::*;
use esp_idf_svc::hal::uart::{self, UartDriver};
use esp_idf_svc::http::Method;
use esp_idf_svc::http::server::{Configuration as HttpConfig, EspHttpServer};
use esp_idf_svc::io::Write;
use esp_idf_svc::mdns::EspMdns;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi,
};
use log::{info, warn};
use terramold_adapter::claim::Claim;
use terramold_adapter::detect::{self, Family, Firmware};
use terramold_adapter::{Adapter, AdapterInfo, MAX_INPUT_BYTES, Request, setup};
use terramold_driver_serial::{Dialect, LinkConfig, Port, SerialDriver};

use crate::ports::{MachinePort, UartPort, UsbPort};
use crate::settings::Settings;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The setup page a phone sees on the adapter's own network.
const SETUP_PAGE: &str = include_str!("setup.html");

type Shared = Arc<Mutex<Adapter<SerialDriver>>>;

fn serial_number() -> String {
    let mut mac = [0u8; 6];
    // SAFETY: the buffer holds the six bytes the call writes.
    unsafe { esp_idf_svc::sys::esp_efuse_mac_get_default(mac.as_mut_ptr()) };
    format!("tma-01-{:02x}{:02x}", mac[4], mac[5])
}

fn main() -> anyhow::Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    let peripherals = Peripherals::take()?;
    let sysloop = EspSystemEventLoop::take()?;
    let partition = EspDefaultNvsPartition::take()?;
    let mut settings = Settings::open(partition.clone())?;
    let serial = serial_number();
    info!("Terramold adapter {serial}, firmware {VERSION}");

    let mut button = PinDriver::input(peripherals.pins.gpio0)?;
    button.set_pull(Pull::Up)?;
    if button.is_low() {
        warn!("button held at power-up: forgetting the Wi-Fi and the claim");
        settings.reset()?;
    }

    let mut wifi = BlockingWifi::wrap(
        EspWifi::new(peripherals.modem, sysloop.clone(), Some(partition))?,
        sysloop,
    )?;

    let Some((ssid, password)) = settings.wifi() else {
        return run_setup(&mut wifi, &mut settings, &serial);
    };
    wifi.set_configuration(&Configuration::Client(ClientConfiguration {
        ssid: ssid
            .as_str()
            .try_into()
            .map_err(|()| anyhow::anyhow!("ssid"))?,
        password: password
            .as_str()
            .try_into()
            .map_err(|()| anyhow::anyhow!("password"))?,
        auth_method: if password.is_empty() {
            AuthMethod::None
        } else {
            AuthMethod::WPA2Personal
        },
        ..Default::default()
    }))?;
    wifi.start()?;
    while let Err(e) = wifi.connect() {
        warn!("Wi-Fi {ssid}: {e}; trying again");
        thread::sleep(Duration::from_secs(5));
    }
    wifi.wait_netif_up()?;
    info!(
        "on {ssid} as {:?}",
        wifi.wifi().sta_netif().get_ip_info()?.ip
    );

    // The machine: USB first, then the serial header.
    UsbPort::start()?;
    let mut port = match UsbPort::open(115_200, Duration::from_secs(10)) {
        Ok(usb) => MachinePort::Usb(usb),
        Err(_) => {
            let uart = UartDriver::new(
                peripherals.uart1,
                peripherals.pins.gpio17,
                peripherals.pins.gpio18,
                Option::<AnyIOPin>::None,
                Option::<AnyIOPin>::None,
                &uart::config::Config::default().baudrate(Hertz(115_200)),
            )?;
            MachinePort::Uart(UartPort::new(uart))
        }
    };
    let firmware = probe(&mut port);
    let dialect = match firmware.as_ref().map(|f| f.family) {
        Some(Family::Marlin) => Dialect::Marlin { fdm_limits: None },
        // Every RepRap firmware answers M115, so a machine that does not
        // is taken for GRBL, which greets only after a reset.
        _ => Dialect::Grbl { limits: None },
    };
    info!("machine: {firmware:?}");
    let driver = SerialDriver::new(port, dialect, LinkConfig::default());

    let info = AdapterInfo {
        serial: serial.clone(),
        version: VERSION.into(),
        firmware,
    };
    let adapter: Shared = Arc::new(Mutex::new(Adapter::new(
        info,
        driver,
        Claim::restore(settings.key_hash()),
    )));
    let settings = Arc::new(Mutex::new(settings));
    let started = Instant::now();

    let mut mdns = EspMdns::take()?;
    let host = setup::setup_network(&serial).to_lowercase();
    mdns.set_hostname(&host)?;
    mdns.set_instance_name(&format!("Terramold adapter {serial}"))?;
    mdns.add_service(
        None,
        "_terramold-adapter",
        "_tcp",
        80,
        &[
            ("serial", serial.as_str()),
            ("version", VERSION),
            ("api", "v1"),
        ],
    )?;

    let _server = serve(adapter.clone(), settings, started)?;

    let mut was_pressed = false;
    loop {
        let pressed = button.is_low();
        if pressed && !was_pressed {
            info!("button pressed: a computer may claim this adapter for a minute");
            if let Ok(mut a) = adapter.lock() {
                a.press_button(started.elapsed().as_secs_f64());
            }
        }
        was_pressed = pressed;
        thread::sleep(Duration::from_millis(50));
    }
}

/// Asks the firmware on `port` who it is, for up to three seconds.
fn probe(port: &mut MachinePort) -> Option<Firmware> {
    port.write(detect::PROBE).ok()?;
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        if let Ok(Some(line)) = port.read_line() {
            if let Some(found) = detect::recognise(&line) {
                return Some(found);
            }
        }
    }
    None
}

fn serve(
    adapter: Shared,
    settings: Arc<Mutex<Settings>>,
    started: Instant,
) -> anyhow::Result<EspHttpServer<'static>> {
    let mut server = EspHttpServer::new(&HttpConfig {
        uri_match_wildcard: true,
        stack_size: 16 * 1024,
        ..Default::default()
    })?;
    for method in [Method::Get, Method::Put, Method::Post] {
        let adapter = adapter.clone();
        let settings = settings.clone();
        server.fn_handler(
            "/v1/adapter*",
            method,
            move |mut req| -> anyhow::Result<()> {
                let mut headers = Vec::new();
                for name in ["authorization", "x-api-key", "x-terramold-digest"] {
                    if let Some(value) = req.header(name) {
                        headers.push((name.to_owned(), value.to_owned()));
                    }
                }
                let length = req.content_len().unwrap_or(0) as usize;
                let mut body = Vec::new();
                if length <= MAX_INPUT_BYTES {
                    body.resize(length, 0);
                    let mut read = 0;
                    while read < length {
                        let n = req.read(&mut body[read..])?;
                        if n == 0 {
                            break;
                        }
                        read += n;
                    }
                    body.truncate(read);
                } else {
                    // Too large: answer without reading it; the adapter says why.
                    body = vec![0; MAX_INPUT_BYTES + 1];
                }
                let request = Request {
                    method: format!("{method:?}").to_uppercase(),
                    path: req.uri().split('?').next().unwrap_or_default().to_owned(),
                    headers,
                    body,
                };
                let response = {
                    let mut a = adapter
                        .lock()
                        .map_err(|_| anyhow::anyhow!("adapter lock"))?;
                    let before = a.claim().key_hash().map(str::to_owned);
                    let response = a.handle(&request, started.elapsed().as_secs_f64());
                    let after = a.claim().key_hash();
                    if before.as_deref() != after {
                        if let Ok(mut s) = settings.lock() {
                            s.set_key_hash(after)?;
                        }
                    }
                    response
                };
                let mut out = req.into_response(
                    response.status,
                    None,
                    &[("Content-Type", "application/json")],
                )?;
                out.write_all(&response.body)?;
                Ok(())
            },
        )?;
    }
    Ok(server)
}

/// Opens the adapter's own network and waits for the setup form.
fn run_setup(
    wifi: &mut BlockingWifi<EspWifi<'static>>,
    settings: &mut Settings,
    serial: &str,
) -> anyhow::Result<()> {
    let name = setup::setup_network(serial);
    wifi.set_configuration(&Configuration::AccessPoint(AccessPointConfiguration {
        ssid: name
            .as_str()
            .try_into()
            .map_err(|()| anyhow::anyhow!("ssid"))?,
        auth_method: AuthMethod::None,
        channel: 6,
        ..Default::default()
    }))?;
    wifi.start()?;
    wifi.wait_netif_up()?;
    info!("setup: join {name} and open http://192.168.71.1");

    let chosen: Arc<Mutex<Option<setup::WifiSettings>>> = Arc::new(Mutex::new(None));
    let mut server = EspHttpServer::new(&HttpConfig::default())?;
    server.fn_handler("/", Method::Get, |req| -> anyhow::Result<()> {
        req.into_ok_response()?.write_all(SETUP_PAGE.as_bytes())?;
        Ok(())
    })?;
    let sink = chosen.clone();
    server.fn_handler(
        "/setup",
        Method::Post,
        move |mut req| -> anyhow::Result<()> {
            let mut body = vec![0u8; 512];
            let n = req.read(&mut body)?;
            match setup::parse_form(&body[..n]) {
                Ok(wifi) => {
                    *sink.lock().map_err(|_| anyhow::anyhow!("lock"))? = Some(wifi);
                    req.into_ok_response()?
                        .write_all(b"<p>Saved. The adapter joins your network now.</p>")?;
                }
                Err(setup::SetupError(message)) => {
                    req.into_status_response(400)?
                        .write_all(message.as_bytes())?;
                }
            }
            Ok(())
        },
    )?;
    loop {
        if let Some(w) = chosen.lock().ok().and_then(|mut c| c.take()) {
            settings.set_wifi(&w.ssid, &w.password)?;
            thread::sleep(Duration::from_secs(1));
            esp_idf_svc::hal::reset::restart();
        }
        thread::sleep(Duration::from_millis(200));
    }
}
