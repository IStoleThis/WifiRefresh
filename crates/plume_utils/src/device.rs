use std::fmt;
use std::path::{Component, Path, PathBuf};

use idevice::core_device_proxy::CoreDeviceProxy;
use idevice::installation_proxy::InstallationProxyClient;
use idevice::lockdown::LockdownClient;
use idevice::misagent::MisagentClient;
use idevice::provider::{IdeviceProvider, UsbmuxdProvider};
use idevice::remote_pairing::{RemotePairingClient, RpPairingFile};
use idevice::rsd::RsdHandshake;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdDevice};
use idevice::utils::installation;
use idevice::{IdeviceService, RemoteXpcClient};
use plume_core::MobileProvision;

use crate::Error;
use crate::options::SignerAppReal;
use idevice::afc::opcode::AfcFopenMode;
use idevice::house_arrest::HouseArrestClient;
use idevice::usbmuxd::UsbmuxdConnection;
use plist::Value;

pub const CONNECTION_LABEL: &str = "plume_info";
pub const INSTALLATION_LABEL: &str = "plume_install";
pub const HOUSE_ARREST_LABEL: &str = "plume_house_arrest";

/// Lockdown domain holding the "Show this iPhone when on Wi-Fi" switch.
const WIRELESS_LOCKDOWN_DOMAIN: &str = "com.apple.mobile.wireless_lockdown";

/// Socket the netmuxd shim from `package/linux/netmuxd.service` listens on. netmuxd
/// relays the system usbmuxd's USB devices and adds Wi-Fi ones, so when it's running
/// Impactor talks to it instead and can refresh apps without a cable.
#[cfg(target_os = "linux")]
pub const NETMUXD_SOCKET_PATH: &str = "/run/netmuxd/usbmuxd";

/// The usbmuxd-protocol daemon to talk to.
///
/// Order: `USBMUXD_SOCKET_ADDRESS` (unix socket path or `IP:port`), then on Linux a
/// running netmuxd shim at [`NETMUXD_SOCKET_PATH`], then the platform default.
pub fn usbmuxd_addr() -> UsbmuxdAddr {
    if std::env::var_os("USBMUXD_SOCKET_ADDRESS").is_some() {
        match UsbmuxdAddr::from_env_var() {
            Ok(addr) => return addr,
            Err(e) => log::warn!("Ignoring invalid USBMUXD_SOCKET_ADDRESS: {e}"),
        }
    }

    #[cfg(target_os = "linux")]
    if std::os::unix::net::UnixStream::connect(NETMUXD_SOCKET_PATH).is_ok() {
        return UsbmuxdAddr::UnixSocket(NETMUXD_SOCKET_PATH.to_string());
    }

    UsbmuxdAddr::default()
}

fn is_default_addr(addr: &UsbmuxdAddr) -> bool {
    match (addr, &UsbmuxdAddr::default()) {
        #[cfg(unix)]
        (UsbmuxdAddr::UnixSocket(a), UsbmuxdAddr::UnixSocket(b)) => a == b,
        (UsbmuxdAddr::TcpSocket(a), UsbmuxdAddr::TcpSocket(b)) => a == b,
        #[allow(unreachable_patterns)]
        _ => false,
    }
}

/// Opens a connection to the daemon from [`usbmuxd_addr`], falling back to the
/// platform default if that one can't be reached.
pub async fn usbmuxd_connection() -> Result<UsbmuxdConnection, Error> {
    let addr = usbmuxd_addr();
    match addr.connect(0).await {
        Ok(connection) => Ok(connection),
        Err(e) if !is_default_addr(&addr) => {
            log::warn!("Couldn't reach usbmuxd at {addr:?} ({e}); trying the default socket");
            Ok(UsbmuxdAddr::default().connect(0).await?)
        }
        Err(e) => Err(e.into()),
    }
}

macro_rules! get_dict_string {
    ($dict:expr, $key:expr) => {
        $dict
            .as_dictionary()
            .and_then(|dict| dict.get($key))
            .and_then(|v| v.as_string())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "".to_string())
    };
}

#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub udid: String,
    pub device_id: u32,
    pub usbmuxd_device: Option<UsbmuxdDevice>,
    // On x86_64 macs, `is_mac` variable should never be true
    // since its only true if the device is added manually.
    pub is_mac: bool,
}

impl Device {
    pub async fn new(usbmuxd_device: UsbmuxdDevice) -> Self {
        let name = Self::get_name_from_usbmuxd_device(&usbmuxd_device)
            .await
            .unwrap_or_default();

        Device {
            name,
            udid: usbmuxd_device.udid.clone(),
            device_id: usbmuxd_device.device_id.clone(),
            usbmuxd_device: Some(usbmuxd_device),
            is_mac: false,
        }
    }

    async fn get_name_from_usbmuxd_device(device: &UsbmuxdDevice) -> Result<String, Error> {
        let provider = device.to_provider(usbmuxd_addr(), CONNECTION_LABEL);

        let mut lockdown = LockdownClient::connect(&provider).await?;
        if let Ok(values) = lockdown.get_value(None, None).await {
            let name = get_dict_string!(values, "DeviceName");
            if !name.is_empty() {
                return Ok(name);
            }
        }

        // Over Wi-Fi, lockdownd only answers inside an authenticated session.
        let mut lockdown = LockdownClient::connect(&provider).await?;
        let pairing_file = provider.get_pairing_file().await?;
        lockdown.start_session(&pairing_file).await?;
        let name = lockdown.get_value(Some("DeviceName"), None).await?;
        Ok(name.as_string().unwrap_or_default().to_string())
    }

    /// True when the device is reached over USB.
    pub fn is_usb(&self) -> bool {
        matches!(
            self.usbmuxd_device.as_ref().map(|d| &d.connection_type),
            Some(Connection::Usb)
        )
    }

    /// True when the device is reached over the network (e.g. through netmuxd).
    pub fn is_network(&self) -> bool {
        matches!(
            self.usbmuxd_device.as_ref().map(|d| &d.connection_type),
            Some(Connection::Network(_))
        )
    }

    fn provider(&self, label: &str) -> Result<UsbmuxdProvider, Error> {
        let device = self
            .usbmuxd_device
            .as_ref()
            .ok_or_else(|| Error::Other("Device is not connected through usbmuxd".to_string()))?;
        Ok(device.to_provider(usbmuxd_addr(), label))
    }

    async fn lockdown_session(&self, label: &str) -> Result<LockdownClient, Error> {
        let provider = self.provider(label)?;
        let mut lockdown = LockdownClient::connect(&provider).await?;
        let pairing_file = provider.get_pairing_file().await?;
        lockdown.start_session(&pairing_file).await?;
        Ok(lockdown)
    }

    /// Whether the device accepts connections over Wi-Fi (Finder's "Show this iPhone
    /// when on Wi-Fi"). A key that was never set reads as off.
    pub async fn wifi_sync_enabled(&self) -> Result<bool, Error> {
        let mut lockdown = self.lockdown_session(CONNECTION_LABEL).await?;
        let value = lockdown
            .get_value(
                Some("EnableWifiConnections"),
                Some(WIRELESS_LOCKDOWN_DOMAIN),
            )
            .await;

        match value {
            Ok(value) => Ok(value.as_boolean().unwrap_or(false)),
            Err(idevice::IdeviceError::UnexpectedResponse(_)) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Turns Wi-Fi connections on or off. While on, the device advertises itself over
    /// Bonjour so a network-capable muxer (netmuxd on Linux, Apple's daemon elsewhere)
    /// can install and refresh apps without a cable. Needs a paired device.
    pub async fn set_wifi_sync(&self, enabled: bool) -> Result<(), Error> {
        let mut lockdown = self.lockdown_session(CONNECTION_LABEL).await?;
        lockdown
            .set_value(
                "EnableWifiConnections",
                enabled.into(),
                Some(WIRELESS_LOCKDOWN_DOMAIN),
            )
            .await?;
        Ok(())
    }

    pub async fn installed_apps(&self) -> Result<Vec<SignerAppReal>, Error> {
        let device = match &self.usbmuxd_device {
            Some(dev) => dev,
            None => return Err(Error::Other("Device is not connected via USB".to_string())),
        };

        let provider = device.to_provider(usbmuxd_addr(), INSTALLATION_LABEL);

        let mut ic = InstallationProxyClient::connect(&provider).await?;
        let apps = ic.get_apps(Some("User"), None).await?;

        let mut found_apps = Vec::new();

        for (bundle_id, info) in apps {
            let app_name = get_app_name_from_info(&info);
            let signer_app = SignerAppReal::from_bundle_identifier_and_name(
                Some(bundle_id.as_str()),
                app_name.as_deref(),
            );

            if signer_app.app.supports_pairing_file_alt()
                && !found_apps
                    .iter()
                    .any(|a: &SignerAppReal| a.bundle_id == signer_app.bundle_id)
            {
                found_apps.push(signer_app);
            }
        }

        Ok(found_apps)
    }

    pub async fn is_app_installed(&self, bundle_id: &str) -> Result<bool, Error> {
        let device = match &self.usbmuxd_device {
            Some(dev) => dev,
            None => return Err(Error::Other("Device is not connected via USB".to_string())),
        };

        let provider = device.to_provider(usbmuxd_addr(), INSTALLATION_LABEL);

        let mut ic = InstallationProxyClient::connect(&provider).await?;
        let apps = ic.get_apps(Some("User"), None).await?;

        Ok(apps.contains_key(bundle_id))
    }

    pub async fn install_profile(&self, profile: &MobileProvision) -> Result<(), Error> {
        if self.usbmuxd_device.is_none() {
            return Err(Error::Other("Device is not connected via USB".to_string()));
        }

        let provider = self
            .usbmuxd_device
            .clone()
            .unwrap()
            .to_provider(usbmuxd_addr(), INSTALLATION_LABEL);

        let mut mc = MisagentClient::connect(&provider).await?;
        mc.install(profile.data.clone()).await?;

        Ok(())
    }

    pub async fn pair(&self) -> Result<(), Error> {
        if self.usbmuxd_device.is_none() {
            return Err(Error::Other("Device is not connected via USB".to_string()));
        }

        let mut usbmuxd = usbmuxd_connection().await?;

        let provider = self
            .usbmuxd_device
            .clone()
            .unwrap()
            .to_provider(usbmuxd_addr(), INSTALLATION_LABEL);

        let mut lc = LockdownClient::connect(&provider).await?;
        let id = uuid::Uuid::new_v4().to_string().to_uppercase();
        let buid = usbmuxd.get_buid().await?;
        let mut pairing_file = lc.pair(id, buid, None).await?;
        pairing_file.udid = Some(self.udid.clone());
        let pairing_file = pairing_file.serialize()?;

        usbmuxd.save_pair_record(&self.udid, pairing_file).await?;

        Ok(())
    }

    pub async fn install_pairing_record(
        &self,
        identifier: &String,
        path: &str,
    ) -> Result<(), Error> {
        if self.usbmuxd_device.is_none() {
            return Err(Error::Other("Device is not connected via USB".to_string()));
        }

        let mut usbmuxd = usbmuxd_connection().await?;
        let provider = self
            .usbmuxd_device
            .clone()
            .unwrap()
            .to_provider(usbmuxd_addr(), HOUSE_ARREST_LABEL);
        let mut pairing_file = usbmuxd.get_pair_record(&self.udid).await?;

        // saving pairing record requires enabling wifi debugging
        // since operations are done over wifi
        let mut lc = LockdownClient::connect(&provider).await?;
        lc.start_session(&pairing_file).await.ok();
        lc.set_value(
            "EnableWifiDebugging",
            true.into(),
            Some("com.apple.mobile.wireless_lockdown"),
        )
        .await
        .ok();

        pairing_file.udid = Some(self.udid.clone());

        let hc = HouseArrestClient::connect(&provider).await?;
        let mut ac = hc.vend_documents(identifier.clone()).await?;
        if let Some(parent) = Path::new(path).parent() {
            let mut current = String::new();
            let has_root = parent.has_root();

            for component in parent.components() {
                if let Component::Normal(dir) = component {
                    if has_root && current.is_empty() {
                        current.push('/');
                    } else if !current.is_empty() && !current.ends_with('/') {
                        current.push('/');
                    }

                    current.push_str(&dir.to_string_lossy());
                    ac.mk_dir(&current).await?;
                }
            }
        }

        let mut f = ac.open(path, AfcFopenMode::Wr).await?;
        f.write_entire(&pairing_file.serialize().unwrap()).await?;

        Ok(())
    }

    pub async fn install_remote_pairing_record(
        &self,
        identifier: &String,
        path: &str,
        path_to_store: PathBuf,
    ) -> Result<(), Error> {
        if self.usbmuxd_device.is_none() {
            return Err(Error::Other("Device is not connected via USB".to_string()));
        }

        let provider = self
            .usbmuxd_device
            .clone()
            .unwrap()
            .to_provider(usbmuxd_addr(), HOUSE_ARREST_LABEL);

        let pairing_file = self.get_rsd_pairing_file(&provider, path_to_store).await?;

        let hc = HouseArrestClient::connect(&provider).await?;
        let mut ac = hc.vend_documents(identifier.clone()).await?;
        if let Some(parent) = Path::new(path).parent() {
            let mut current = String::new();
            let has_root = parent.has_root();

            for component in parent.components() {
                if let Component::Normal(dir) = component {
                    if has_root && current.is_empty() {
                        current.push('/');
                    } else if !current.is_empty() && !current.ends_with('/') {
                        current.push('/');
                    }

                    current.push_str(&dir.to_string_lossy());
                    ac.mk_dir(&current).await?;
                }
            }
        }

        let mut f = ac.open(path, AfcFopenMode::Wr).await?;
        f.write_entire(&pairing_file.to_bytes()).await?;

        Ok(())
    }

    async fn get_rsd_pairing_file(
        &self,
        provider: &UsbmuxdProvider,
        path: PathBuf,
    ) -> Result<RpPairingFile, Error> {
        let pairing_file_path = path.join(format!("plume_{}.plist", self.udid));

        if pairing_file_path.exists() {
            return Ok(RpPairingFile::read_from_file(pairing_file_path).await?);
        } else {
            let cdp = CoreDeviceProxy::connect(provider).await?;
            let cdp_port = cdp.tunnel_info().server_rsd_port;
            let cdp_adapter = cdp.create_software_tunnel()?;
            let mut cdp_adapter = cdp_adapter.to_async_handle();

            let cdp_stream = cdp_adapter.connect(cdp_port).await?;
            let cdp_handshake = RsdHandshake::new(cdp_stream).await?;

            let tunnel_service = cdp_handshake
                .services
                .get("com.apple.internal.dt.coredevice.untrusted.tunnelservice")
                .ok_or_else(|| Error::Other("Tunnel service not found".to_string()))?;

            let tunnel_service_stream = cdp_adapter.connect(tunnel_service.port).await?;
            let mut remote_xpc = RemoteXpcClient::new(tunnel_service_stream).await?;
            remote_xpc.do_handshake().await?;
            let _ = remote_xpc.recv_root().await;

            let suffix: String = uuid::Uuid::new_v4()
                .simple()
                .to_string()
                .chars()
                .take(6)
                .collect();

            let hostname = format!("plume-{}", suffix);

            let mut pairing_file = RpPairingFile::generate(&hostname);
            let mut pairing_client =
                RemotePairingClient::new(remote_xpc, &hostname, &mut pairing_file);
            pairing_client
                .connect(async |_| "000000".to_string(), ())
                .await?;

            let tunnel_service_stream = cdp_adapter.connect(tunnel_service.port).await?;
            let mut remote_xpc = RemoteXpcClient::new(tunnel_service_stream).await?;
            remote_xpc.do_handshake().await?;
            let _ = remote_xpc.recv_root().await;
            let mut pairing_client =
                RemotePairingClient::new(remote_xpc, &hostname, &mut pairing_file);
            pairing_client
                .connect(async |_| "000000".to_string(), ())
                .await?;

            let pairing_file_bytes = pairing_file.to_bytes();

            tokio::fs::write(&pairing_file_path, &pairing_file_bytes).await?;

            Ok(pairing_file)
        }
    }

    pub async fn install_app<F, Fut>(
        &self,
        app_path: &PathBuf,
        progress_callback: F,
    ) -> Result<(), Error>
    where
        F: FnMut(i32) -> Fut + Send + Clone + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        if self.usbmuxd_device.is_none() {
            return Err(Error::Other("Device is not connected via USB".to_string()));
        }

        let provider = self
            .usbmuxd_device
            .clone()
            .unwrap()
            .to_provider(usbmuxd_addr(), INSTALLATION_LABEL);

        let callback = move |(progress, _): (u64, ())| {
            let mut cb = progress_callback.clone();
            async move {
                cb(progress as i32).await;
            }
        };

        let state = ();

        installation::install_package_with_callback(&provider, app_path, None, callback, state)
            .await?;

        Ok(())
    }
}

fn get_app_name_from_info(info: &Value) -> Option<String> {
    let dict = info.as_dictionary()?;
    dict.get("CFBundleDisplayName")
        .and_then(|value| value.as_string())
        .or_else(|| dict.get("CFBundleName").and_then(|value| value.as_string()))
        .or_else(|| {
            dict.get("CFBundleExecutable")
                .and_then(|value| value.as_string())
        })
        .map(|value| value.to_string())
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{}] {}",
            match &self.usbmuxd_device {
                Some(device) => match &device.connection_type {
                    Connection::Usb => "USB",
                    Connection::Network(_) => "WiFi",
                    Connection::Unknown(_) => "Unknown",
                },
                None => "LOCAL",
            },
            self.name
        )
    }
}

/// Finds a connected device by usbmuxd device ID or by UDID. When the same device is
/// visible over both USB and Wi-Fi, the USB connection wins.
pub async fn get_device_for_id(id: &str) -> Result<Device, Error> {
    let mut usbmuxd = usbmuxd_connection().await?;
    let mut matches: Vec<UsbmuxdDevice> = usbmuxd
        .get_devices()
        .await?
        .into_iter()
        .filter(|d| d.device_id.to_string() == id || d.udid.eq_ignore_ascii_case(id))
        .collect();

    matches.sort_by_key(|d| !matches!(d.connection_type, Connection::Usb));

    let usbmuxd_device = matches
        .into_iter()
        .next()
        .ok_or_else(|| Error::Other(format!("Device {id} not found")))?;

    Ok(Device::new(usbmuxd_device).await)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub async fn install_app_mac(app_path: &PathBuf) -> Result<(), Error> {
    use crate::copy_dir_recursively;
    use std::env;
    use tokio::fs;
    use uuid::Uuid;

    let stage_dir = env::temp_dir().join(format!(
        "plume_mac_stage_{}",
        Uuid::new_v4().to_string().to_uppercase()
    ));
    let app_name = app_path
        .file_name()
        .ok_or(Error::Other("Invalid app path".to_string()))?;

    // iOS Apps on macOS need to be wrapped in a special structure, more specifically
    // ```
    // LiveContainer.app
    // ├── WrappedBundle -> Wrapper/LiveContainer.app
    // └── Wrapper
    //     └── LiveContainer.app
    // ```
    // Then install to /Applications/...

    let outer_app_dir = stage_dir.join(app_name);
    let wrapper_dir = outer_app_dir.join("Wrapper");

    fs::create_dir_all(&wrapper_dir).await?;

    copy_dir_recursively(app_path, &wrapper_dir.join(app_name)).await?;

    let wrapped_bundle_path = outer_app_dir.join("WrappedBundle");
    fs::symlink(
        PathBuf::from("Wrapper").join(app_name),
        &wrapped_bundle_path,
    )
    .await?;

    let applications_dir = PathBuf::from("/Applications/iOS");
    fs::create_dir_all(&applications_dir).await?;

    let applications_dir = applications_dir.join(app_name);

    fs::remove_dir_all(&applications_dir).await.ok();

    fs::rename(&outer_app_dir, &applications_dir)
        .await
        .map_err(|_| Error::BundleFailedToCopy(applications_dir.to_string_lossy().into_owned()))?;

    Ok(())
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub async fn install_app_mac(_app_path: &PathBuf) -> Result<(), Error> {
    Ok(())
}
