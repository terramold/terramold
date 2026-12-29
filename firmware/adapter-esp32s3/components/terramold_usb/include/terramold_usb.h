// The machine's USB serial port, seen from the adapter's USB host port.
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Starts the USB host. Call once.
int tm_usb_start(void);

// Waits up to timeout_ms for a USB serial device (CDC-ACM, CH34x, CP210x or
// FTDI) and opens it at baud_rate, 8N1, with DTR and RTS set. Returns 0 when
// a device is open.
int tm_usb_open(uint32_t baud_rate, uint32_t timeout_ms);

// Whether the device is still attached.
int tm_usb_connected(void);

// Writes len bytes. Returns 0 on success.
int tm_usb_write(const uint8_t *data, size_t len);

// Reads up to len bytes, waiting up to timeout_ms. Returns how many bytes
// were read, or -1 when the device is gone.
int tm_usb_read(uint8_t *data, size_t len, uint32_t timeout_ms);

#ifdef __cplusplus
}
#endif
