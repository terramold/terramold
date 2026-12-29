#!/bin/bash -e
# Installs the Terramold agent as a system service that starts with the Pi.
# `files/terramold` is the arm64 agent, put there by the image workflow.

install -m 755 files/terramold "${ROOTFS_DIR}/usr/local/bin/terramold"
install -d -m 755 "${ROOTFS_DIR}/usr/local/lib/terramold"
install -m 755 files/pairing.sh "${ROOTFS_DIR}/usr/local/lib/terramold/pairing.sh"
install -m 644 files/terramold.service "${ROOTFS_DIR}/etc/systemd/system/terramold.service"
install -m 644 files/terramold-pairing.service "${ROOTFS_DIR}/etc/systemd/system/terramold-pairing.service"
install -m 644 files/terramold.avahi.service "${ROOTFS_DIR}/etc/avahi/services/terramold.service"

on_chroot << EOF
id -u terramold >/dev/null 2>&1 || useradd --system --home-dir /var/lib/terramold --create-home \
	--shell /usr/sbin/nologin --groups dialout,plugdev terramold
systemctl enable terramold.service terramold-pairing.service avahi-daemon.service
EOF
