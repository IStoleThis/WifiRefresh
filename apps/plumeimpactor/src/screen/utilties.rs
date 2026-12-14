use iced::widget::{button, column, container, row, rule, scrollable, text, toggler};
use iced::{Center, Color, Element, Task};
use rust_i18n::t;

use crate::appearance;
use crate::defaults::get_data_path;
use plume_utils::{Device, SignerAppReal};
use std::collections::HashMap;

#[derive(Debug, Clone)]
struct StatusMessage {
    text: String,
    is_error: bool,
}

impl StatusMessage {
    fn success(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }

    fn color(&self) -> Color {
        if self.is_error {
            Color::from_rgb(0.9, 0.2, 0.2)
        } else {
            Color::from_rgb(0.2, 0.8, 0.4)
        }
    }
}

#[allow(unused)]
#[derive(Debug, Clone)]
pub enum Message {
    RefreshApps(bool),
    AppsLoaded(Result<Vec<SignerAppReal>, String>),
    InstallPairingFile(SignerAppReal),
    Trust,
    PairResult(Result<(), String>),
    InstallPairingResult(String, Result<(), String>),
    ToggleRPPairing(bool),
    ToggleWifiSync(bool),
    WifiSyncLoaded(Result<bool, String>),
}

#[derive(Debug, Clone)]
pub struct UtilitiesScreen {
    device: Option<Device>,
    installed_apps: Vec<SignerAppReal>,
    status_message: Option<StatusMessage>,
    app_statuses: HashMap<String, StatusMessage>,
    loading: bool,
    trust_loading: bool,
    pub rppairing_enabled: bool,
    /// Whether the device accepts Wi-Fi connections; `None` until read.
    wifi_sync: Option<bool>,
    wifi_sync_loading: bool,
    wifi_sync_error: Option<String>,
}

impl UtilitiesScreen {
    pub fn new(device: Option<Device>) -> Self {
        let mut screen = Self {
            device,
            installed_apps: Vec::new(),
            status_message: None,
            app_statuses: HashMap::new(),
            loading: false,
            trust_loading: false,
            rppairing_enabled: false,
            wifi_sync: None,
            wifi_sync_loading: false,
            wifi_sync_error: None,
        };

        if screen.device.as_ref().map(|d| d.is_mac).unwrap_or(false) {
            screen.status_message = Some(StatusMessage::error(t!(
                "utilities_mac_devices_not_supported"
            )));
        }

        screen
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::RefreshApps(_) => {
                self.loading = true;
                self.status_message = None;
                self.app_statuses.clear();
                if let Some(device) = &self.device {
                    if device.is_mac {
                        return Task::none();
                    }

                    let device = device.clone();
                    let (tx, rx) = std::sync::mpsc::sync_channel(1);

                    std::thread::spawn(move || {
                        let rt = tokio::runtime::Runtime::new().unwrap();
                        let result = rt.block_on(async move {
                            device
                                .installed_apps()
                                .await
                                .map_err(|e| format!("Failed to load apps: {}", e))
                        });
                        let _ = tx.send(result);
                    });

                    let apps_task = Task::perform(
                        async move {
                            std::thread::spawn(move || {
                                rx.recv()
                                    .unwrap_or_else(|_| Err("Failed to receive result".to_string()))
                            })
                            .join()
                            .unwrap()
                        },
                        Message::AppsLoaded,
                    );

                    Task::batch([apps_task, self.load_wifi_sync()])
                } else {
                    Task::done(Message::AppsLoaded(Err("No device connected".to_string())))
                }
            }
            Message::AppsLoaded(result) => {
                self.loading = false;
                match result {
                    Ok(apps) => {
                        self.installed_apps = apps;
                        self.status_message = None;
                    }
                    Err(e) => {
                        self.status_message = Some(StatusMessage::error(e));
                        self.installed_apps.clear();
                    }
                }
                Task::none()
            }
            Message::InstallPairingFile(app) => {
                if let Some(device) = &self.device {
                    let device = device.clone();
                    let bundle_id = app.bundle_id.clone().unwrap_or_default();
                    let pairing_path = app.app.pairing_file_path().unwrap_or_default();
                    let app_key = Self::app_key(&app);
                    let (tx, rx) = std::sync::mpsc::sync_channel(1);

                    let rppairing_enabled = self.rppairing_enabled;

                    std::thread::spawn(move || {
                        let rt = tokio::runtime::Runtime::new().unwrap();
                        let result = rt.block_on(async move {
                            if rppairing_enabled {
                                device
                                    .install_remote_pairing_record(
                                        &bundle_id,
                                        &pairing_path,
                                        get_data_path(),
                                    )
                                    .await
                                    .map_err(|e| {
                                        format!("Failed to install remote pairing record: {}", e)
                                    })
                            } else {
                                device
                                    .install_pairing_record(&bundle_id, &pairing_path)
                                    .await
                                    .map_err(|e| format!("Failed to install pairing record: {}", e))
                            }
                        });
                        let _ = tx.send(result);
                    });

                    Task::perform(
                        async move {
                            std::thread::spawn(move || {
                                rx.recv()
                                    .unwrap_or_else(|_| Err("Failed to receive result".to_string()))
                            })
                            .join()
                            .unwrap()
                        },
                        move |result| Message::InstallPairingResult(app_key, result),
                    )
                } else {
                    Task::none()
                }
            }
            Message::Trust => {
                self.trust_loading = true;
                self.status_message = None;
                if let Some(device) = &self.device {
                    let device = device.clone();
                    let (tx, rx) = std::sync::mpsc::sync_channel(1);

                    std::thread::spawn(move || {
                        let rt = tokio::runtime::Runtime::new().unwrap();
                        let result = rt.block_on(async move {
                            device
                                .pair()
                                .await
                                .map_err(|e| format!("Failed to pair: {}", e))
                        });
                        let _ = tx.send(result);
                    });

                    Task::perform(
                        async move {
                            std::thread::spawn(move || {
                                rx.recv()
                                    .unwrap_or_else(|_| Err("Failed to receive result".to_string()))
                            })
                            .join()
                            .unwrap()
                        },
                        Message::PairResult,
                    )
                } else {
                    Task::none()
                }
            }
            Message::PairResult(result) => {
                self.trust_loading = false;
                match result {
                    Ok(_) => {
                        self.status_message =
                            Some(StatusMessage::success(t!("utilities_paired_success")));
                    }
                    Err(e) => {
                        self.status_message = Some(StatusMessage::error(e));
                    }
                }
                Task::none()
            }
            Message::InstallPairingResult(app_key, result) => {
                let status = match result {
                    Ok(_) => StatusMessage::success(t!("utilities_device_paired_success")),
                    Err(e) => StatusMessage::error(e),
                };
                self.app_statuses.insert(app_key, status);
                Task::none()
            }
            Message::ToggleRPPairing(enabled) => {
                self.rppairing_enabled = enabled;
                Task::perform(async move { Message::RefreshApps(enabled) }, |msg| msg)
            }
            Message::ToggleWifiSync(enabled) => {
                let Some(device) = self.device.clone() else {
                    return Task::none();
                };
                self.wifi_sync_loading = true;
                self.wifi_sync_error = None;
                device_task(
                    device,
                    move |device| async move {
                        device
                            .set_wifi_sync(enabled)
                            .await
                            .map(|_| enabled)
                            .map_err(|e| format!("Failed to change Wi-Fi sync: {e}"))
                    },
                    Message::WifiSyncLoaded,
                )
            }
            Message::WifiSyncLoaded(result) => {
                self.wifi_sync_loading = false;
                match result {
                    Ok(enabled) => {
                        self.wifi_sync = Some(enabled);
                        self.wifi_sync_error = None;
                    }
                    Err(e) => self.wifi_sync_error = Some(e),
                }
                Task::none()
            }
        }
    }

    /// Reads the device's Wi-Fi sync switch in the background.
    fn load_wifi_sync(&mut self) -> Task<Message> {
        let Some(device) = self.device.clone() else {
            return Task::none();
        };
        if device.is_mac || device.usbmuxd_device.is_none() {
            return Task::none();
        }

        self.wifi_sync_loading = true;
        device_task(
            device,
            |device| async move {
                device
                    .wifi_sync_enabled()
                    .await
                    .map_err(|e| format!("Failed to read Wi-Fi sync: {e}"))
            },
            Message::WifiSyncLoaded,
        )
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut content = column![].spacing(appearance::THEME_PADDING);

        if let Some(ref device) = self.device {
            content = content.push(
                column![
                    text(format!("Name: {}", device.name)),
                    text(format!("UDID: {}", device.udid)),
                ]
                .spacing(4),
            );
        } else {
            content = content.push(
                text(t!("utilities_no_device_connected")).color(Color::from_rgb(0.7, 0.7, 0.7)),
            );
        }

        if let Some(ref status) = self.status_message {
            content = content.push(text(&status.text).size(14).color(status.color()));
        }

        if self.device.is_some() && !self.device.as_ref().unwrap().is_mac {
            let refresh_button_text = if self.loading {
                t!("utilities_loading")
            } else {
                t!("utilities_refresh_installed_apps")
            };

            let trust_button_text = if self.trust_loading {
                t!("utilities_pairing")
            } else {
                t!("utilities_trust_device")
            };

            content = content.push(
                row![
                    button(text(trust_button_text).align_x(Center))
                        .on_press_maybe(if self.trust_loading {
                            None
                        } else {
                            Some(Message::Trust)
                        })
                        .style(appearance::s_button)
                        .width(iced::Length::Fill),
                    button(text(refresh_button_text).align_x(Center))
                        .on_press_maybe(if self.loading {
                            None
                        } else {
                            Some(Message::RefreshApps(self.rppairing_enabled))
                        })
                        .style(appearance::s_button)
                        .width(iced::Length::Fill),
                ]
                .spacing(appearance::THEME_PADDING),
            );
        }

        let toggle = toggler(self.rppairing_enabled)
            .label(t!("utilities_use_remote_pairing"))
            .on_toggle(Message::ToggleRPPairing);

        content = content.push(toggle);

        if let Some(device) = self.device.as_ref().filter(|d| !d.is_mac) {
            content = content.push(self.view_wifi_sync(device));
        }

        if !self.installed_apps.is_empty() {
            content = content
                .push(container(rule::horizontal(1)).padding([appearance::THEME_PADDING, 0.0]));

            let mut apps_list = column![].spacing(4);

            for app in &self.installed_apps {
                let app_key = Self::app_key(app);
                let mut app_row = column![
                    row![
                        text(format!(
                            "{} ({})",
                            app.app.to_string(),
                            app.bundle_id.clone().unwrap_or("???".to_string())
                        ))
                        .size(14)
                        .width(iced::Length::Fill),
                        button(text(t!("utilities_install_pairing")).align_x(Center))
                            .on_press(Message::InstallPairingFile(app.clone()))
                            .style(appearance::s_button)
                    ]
                    .spacing(appearance::THEME_PADDING)
                    .align_y(Center)
                ]
                .spacing(4);

                if let Some(status) = self.app_statuses.get(&app_key) {
                    app_row = app_row.push(text(&status.text).size(13).color(status.color()));
                }

                apps_list = apps_list.push(app_row);
            }

            content = content.push(apps_list);
        }

        container(scrollable(content)).into()
    }

    fn view_wifi_sync(&self, device: &Device) -> Element<'_, Message> {
        let wifi_toggle = toggler(self.wifi_sync.unwrap_or(false))
            .label(t!("utilities_wifi_sync"))
            .on_toggle_maybe((!self.wifi_sync_loading).then_some(Message::ToggleWifiSync));

        let hint = if self.wifi_sync_loading {
            Some(t!("utilities_wifi_sync_loading"))
        } else if device.is_network() {
            Some(t!("utilities_wifi_sync_connected_over_wifi"))
        } else {
            match self.wifi_sync {
                Some(true) => Some(t!("utilities_wifi_sync_on")),
                Some(false) => Some(t!("utilities_wifi_sync_off")),
                None => None,
            }
        };

        let mut section = column![wifi_toggle].spacing(4);

        if let Some(hint) = hint {
            section = section.push(text(hint).size(12).color(Color::from_rgb(0.7, 0.7, 0.7)));
        }

        if let Some(error) = &self.wifi_sync_error {
            section = section.push(text(error).size(12).color(Color::from_rgb(0.9, 0.2, 0.2)));
        }

        section.into()
    }

    fn app_key(app: &SignerAppReal) -> String {
        app.bundle_id.clone().unwrap_or_else(|| app.app.to_string())
    }
}

/// Runs a device operation on its own runtime thread (lockdown calls block on
/// device I/O) and turns the result into a message for the UI.
fn device_task<T, F, Fut>(
    device: Device,
    operation: F,
    on_done: fn(Result<T, String>) -> Message,
) -> Task<Message>
where
    T: Send + 'static,
    F: FnOnce(Device) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let (tx, rx) = std::sync::mpsc::sync_channel(1);

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _ = tx.send(rt.block_on(operation(device)));
    });

    Task::perform(
        async move {
            std::thread::spawn(move || {
                rx.recv()
                    .unwrap_or_else(|_| Err("Failed to receive result".to_string()))
            })
            .join()
            .unwrap()
        },
        on_done,
    )
}
