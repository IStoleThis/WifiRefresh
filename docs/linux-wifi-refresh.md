# Wi-Fi install and auto-refresh on Linux

On macOS and Windows, Apple's own device service reaches iPhones over Wi-Fi. On Linux,
`usbmuxd` only handles USB, so upstream Impactor can only auto-refresh while the phone is
plugged in. This fork adds support for [netmuxd](https://github.com/jkcoxson/netmuxd),
which fills that gap.

## How the pieces fit

```
Impactor ──► netmuxd (/run/netmuxd/usbmuxd) ──► usbmuxd (/var/run/usbmuxd) ──► USB devices
                    └────────────────────────────────────────────────────────► Wi-Fi devices (Bonjour)
```

- **usbmuxd** (from your distro) keeps handling USB, exactly as before.
- **netmuxd** runs in *shim mode*: it forwards USB requests to usbmuxd and adds the
  devices it finds on your network. It keeps serving Wi-Fi devices even after usbmuxd
  exits (Linux usbmuxd stops once the last cable is unplugged).
- **Impactor** uses `/run/netmuxd/usbmuxd` automatically whenever netmuxd is running,
  and falls back to `/var/run/usbmuxd` otherwise. To point it somewhere else, set
  `USBMUXD_SOCKET_ADDRESS` to a socket path or `IP:port`.

## 1. Build and install netmuxd

You need a Rust toolchain (`rustup` or your distro's `cargo`).

```sh
git clone https://github.com/jkcoxson/netmuxd
cd netmuxd
cargo build --release
sudo install -m 755 target/release/netmuxd /usr/local/bin/netmuxd
```

## 2. Run it as a service

From this repository:

```sh
sudo install -m 644 package/linux/netmuxd.service /etc/systemd/system/netmuxd.service
sudo systemctl daemon-reload
sudo systemctl enable --now netmuxd
```

Check that it's up: `ls -l /run/netmuxd/usbmuxd` should show `srw-rw-rw-`, and
`journalctl -u netmuxd -f` shows what it's doing.

## 3. Pair once over USB and turn on Wi-Fi sync

1. Plug the phone in, unlock it and tap **Trust** (or use **Utilities → Trust Device**).
2. In **Utilities**, switch on **Wi-Fi Sync**. From a terminal:
   `plumesign device --wifi-sync on` (use `status` to check, `off` to undo).
3. Unplug. After a few seconds the phone shows up again as `[WiFi] <name>` in the
   device picker.

The phone and the computer have to be on the same network and subnet.

## 4. Auto-refresh

Install apps with **Auto Refresh** ticked, as usual. Keep Impactor running in the tray
(**Settings → Launch on Startup** helps). Every few minutes it refreshes apps that are
about 3 days from expiring, over USB when the phone is plugged in and over Wi-Fi when
it isn't.

## Troubleshooting

- **The phone doesn't appear over Wi-Fi.** Make sure Wi-Fi Sync is on, the phone is
  unlocked or charging (a sleeping iPhone stops answering Bonjour), and your firewall
  lets in mDNS (UDP 5353).
- **"Broken pipe" in the netmuxd log.** The phone only accepts Wi-Fi connections from
  its own subnet. See "Network devices on another subnet" in the netmuxd README.
- **Impactor still only sees USB devices.** Restart Impactor after starting netmuxd the
  first time, and check that nothing sets `USBMUXD_SOCKET_ADDRESS` to another socket.
- **More detail.** Set `Environment=RUST_LOG=debug` in the unit and
  `sudo systemctl restart netmuxd`.

## Without systemd

```sh
sudo netmuxd --upstream-usbmuxd /var/run/usbmuxd --socket-path /run/netmuxd/usbmuxd
```
