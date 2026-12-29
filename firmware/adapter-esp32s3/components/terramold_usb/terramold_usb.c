// Opens the USB serial chip of a machine's controller board through the
// ESP-IDF USB host library and its virtual COM port drivers.

#include "terramold_usb.h"

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/stream_buffer.h"
#include "freertos/task.h"
#include "usb/cdc_acm_host.h"
#include "usb/usb_host.h"
#include "usb/vcp_ch34x.h"
#include "usb/vcp_cp210x.h"
#include "usb/vcp_ftdi.h"

static const char *TAG = "terramold_usb";

static StreamBufferHandle_t s_rx;
static cdc_acm_dev_hdl_t s_dev;
static volatile int s_connected;

static void host_task(void *arg) {
    (void)arg;
    for (;;) {
        uint32_t flags;
        usb_host_lib_handle_events(portMAX_DELAY, &flags);
        if (flags & USB_HOST_LIB_EVENT_FLAGS_NO_CLIENTS) {
            usb_host_device_free_all();
        }
    }
}

static bool on_data(const uint8_t *data, size_t len, void *arg) {
    (void)arg;
    xStreamBufferSend(s_rx, data, len, 0);
    return true;
}

static void on_event(const cdc_acm_host_dev_event_data_t *event, void *arg) {
    (void)arg;
    if (event->type == CDC_ACM_HOST_DEVICE_DISCONNECTED) {
        ESP_LOGW(TAG, "machine disconnected");
        s_connected = 0;
        cdc_acm_host_close(event->data.cdc_hdl);
        s_dev = NULL;
    }
}

int tm_usb_start(void) {
    s_rx = xStreamBufferCreate(16 * 1024, 1);
    if (s_rx == NULL) {
        return -1;
    }
    const usb_host_config_t host = {
        .skip_phy_setup = false,
        .intr_flags = ESP_INTR_FLAG_LEVEL1,
    };
    if (usb_host_install(&host) != ESP_OK) {
        return -1;
    }
    if (xTaskCreate(host_task, "usb_host", 4096, NULL, 10, NULL) != pdPASS) {
        return -1;
    }
    return cdc_acm_host_install(NULL) == ESP_OK ? 0 : -1;
}

int tm_usb_open(uint32_t baud_rate, uint32_t timeout_ms) {
    const cdc_acm_host_device_config_t config = {
        .connection_timeout_ms = timeout_ms,
        .out_buffer_size = 512,
        .in_buffer_size = 512,
        .event_cb = on_event,
        .data_cb = on_data,
        .user_arg = NULL,
    };
    cdc_acm_dev_hdl_t dev = NULL;
    // Most hobby controller boards carry one of these chips.
    if (ch34x_vcp_open(CH340_PID, 0, &config, &dev) != ESP_OK &&
        cp210x_vcp_open(CP210X_PID, 0, &config, &dev) != ESP_OK &&
        ftdi_vcp_open(FTDI_FT232_PID, 0, &config, &dev) != ESP_OK &&
        cdc_acm_host_open(CDC_HOST_ANY_VID, CDC_HOST_ANY_PID, 0, &config, &dev) != ESP_OK) {
        return -1;
    }
    cdc_acm_line_coding_t coding = {
        .dwDTERate = baud_rate,
        .bCharFormat = 0,
        .bParityType = 0,
        .bDataBits = 8,
    };
    cdc_acm_host_line_coding_set(dev, &coding);
    cdc_acm_host_set_control_line_state(dev, true, true);
    xStreamBufferReset(s_rx);
    s_dev = dev;
    s_connected = 1;
    return 0;
}

int tm_usb_connected(void) {
    return s_connected;
}

int tm_usb_write(const uint8_t *data, size_t len) {
    if (!s_connected || s_dev == NULL) {
        return -1;
    }
    return cdc_acm_host_data_tx_blocking(s_dev, data, len, 1000) == ESP_OK ? 0 : -1;
}

int tm_usb_read(uint8_t *data, size_t len, uint32_t timeout_ms) {
    size_t n = xStreamBufferReceive(s_rx, data, len, pdMS_TO_TICKS(timeout_ms));
    if (n == 0 && !s_connected) {
        return -1;
    }
    return (int)n;
}
