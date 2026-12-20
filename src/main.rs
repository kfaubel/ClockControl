use std::collections::VecDeque;
use std::convert::TryInto;
use std::net::UdpSocket;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use embedded_svc::{
    ipv4::{Configuration as IpConfiguration, Mask, RouterConfiguration, Subnet},
    wifi::{
        AccessPointConfiguration, AuthMethod, ClientConfiguration, Configuration,
    },
};
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::delay::{FreeRtos, BLOCK};
use esp_idf_svc::hal::gpio::{PinDriver, Pull};
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::units::*;
use esp_idf_svc::http::server::{Configuration as HttpConfig, EspHttpServer};
use esp_idf_svc::http::Method;
use esp_idf_svc::io::Write;
use esp_idf_svc::mdns::EspMdns;
use esp_idf_svc::netif::{EspNetif, NetifConfiguration, NetifStack};
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs};
use esp_idf_svc::wifi::{BlockingWifi, EspWifi, WifiDeviceId, WifiDriver};

const DS3231_ADDRESS: u8 = 0x68;
const DEFAULT_PULSE_DURATION_MS: u64 = 1000;
const DEFAULT_EXTRA_INTERVAL_SECONDS: u32 = 5;
const MIN_PULSE_DURATION_MS: u64 = 250;
const MAX_PULSE_DURATION_MS: u64 = 5000;
const MIN_EXTRA_INTERVAL_SECONDS: u32 = 2;
const MAX_EXTRA_INTERVAL_SECONDS: u32 = 10;
const MAX_TIMED_SECONDS: u32 = 23 * 60 * 60 + 59 * 60;
const MAX_EXTRA_PULSES: u32 = 23 * 60 + 59;
const AP_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClockSource {
    Ds3231,
    Simulation,
    Stopped,
}

struct ControlState {
    paused: bool,
    rtc_lost: bool,
    clock_source: ClockSource,
    skip_remaining: u32,
    skip_total: u32,
    extra_remaining: u32,
    extra_total: u32,
    extra_tick: u32,
    relay_active: bool,
    pulse_count: u64,
    pulses: VecDeque<(Instant, Instant)>,
    pulse_duration_ms: u64,
    extra_interval_seconds: u32,
    last_manual_pulse: Option<Instant>,
}

struct WifiRuntime {
    station_ssid: Option<String>,
    station_password: Option<String>,
    station_connected: bool,
    station_ip: Option<Ipv4Addr>,
    ui_seen: bool,
    retry_attempts: u32,
    next_retry: Option<Instant>,
    save_credentials: Option<(String, String)>,
    forget_credentials: bool,
    reconnect_requested: bool,
}

impl WifiRuntime {
    fn new(station_ssid: Option<String>, station_password: Option<String>) -> Self {
        Self {
            station_ssid,
            station_password,
            station_connected: false,
            station_ip: None,
            ui_seen: false,
            retry_attempts: 0,
            next_retry: None,
            save_credentials: None,
            forget_credentials: false,
            reconnect_requested: false,
        }
    }
}

fn ap_configuration(ssid: &str) -> AccessPointConfiguration {
    AccessPointConfiguration {
        ssid: ssid.try_into().unwrap(),
        ssid_hidden: false,
        auth_method: AuthMethod::None,
        password: "".try_into().unwrap(),
        channel: 1,
        max_connections: 4,
        ..Default::default()
    }
}

impl ControlState {
    fn new(
        clock_source: ClockSource,
        pulse_duration_ms: u64,
        extra_interval_seconds: u32,
    ) -> Self {
        Self {
            paused: false,
            rtc_lost: false,
            clock_source,
            skip_remaining: 0,
            skip_total: 0,
            extra_remaining: 0,
            extra_total: 0,
            extra_tick: 0,
            relay_active: false,
            pulse_count: 0,
            pulses: VecDeque::new(),
            pulse_duration_ms,
            extra_interval_seconds,
            last_manual_pulse: None,
        }
    }

    fn advance_pulse(&mut self) {
        if self.paused || self.rtc_lost {
            return;
        }

        let now = Instant::now();
        let start = if let Some((_, previous_end)) = self.pulses.back() {
            if *previous_end > now {
                *previous_end
            } else {
                now
            }
        } else {
            now
        };
        let end = start + Duration::from_millis(self.pulse_duration_ms);
        self.pulses.push_back((start, end));
        self.pulse_count += 1;
    }

    fn advance_manual_pulse(&mut self) -> bool {
        if self.paused || self.rtc_lost {
            return false;
        }

        let now = Instant::now();
        if let Some(last) = self.last_manual_pulse {
            if now.duration_since(last)
                < Duration::from_secs(self.extra_interval_seconds as u64)
            {
                return false;
            }
        }

        self.last_manual_pulse = Some(now);
        self.advance_pulse();
        true
    }

    fn clear_pulses(&mut self) {
        self.pulses.clear();
        self.relay_active = false;
    }
}

fn bcd_to_u8(value: u8) -> Option<u8> {
    let bcd = value & 0x7f;
    let tens = (bcd >> 4) as u8;
    let ones = (bcd & 0x0f) as u8;
    if tens > 9 || ones > 9 {
        None
    } else {
        Some(tens * 10 + ones)
    }
}

fn read_ds3231(i2c: &mut I2cDriver<'_>) -> Result<(u8, u8, u8)> {
    let mut registers = [0u8; 7];
    i2c.write_read(DS3231_ADDRESS, &[0x00], &mut registers, BLOCK)?;
    let seconds = bcd_to_u8(registers[0]).ok_or_else(|| anyhow::anyhow!("Invalid DS3231 seconds"))?;
    let minutes = bcd_to_u8(registers[1]).ok_or_else(|| anyhow::anyhow!("Invalid DS3231 minutes"))?;
    let hours = bcd_to_u8(registers[2]).ok_or_else(|| anyhow::anyhow!("Invalid DS3231 hours"))?;
    if seconds >= 60 || minutes >= 60 || hours >= 24 {
        anyhow::bail!("Invalid DS3231 time");
    }
    Ok((hours, minutes, seconds))
}

fn query_value(uri: &str, key: &str) -> Option<u32> {
    uri.split('?').nth(1)?.split('&').find_map(|pair| {
        let mut parts = pair.splitn(2, '=');
        if parts.next()?.eq_ignore_ascii_case(key) {
            parts.next()?.parse::<u32>().ok()
        } else {
            None
        }
    })
}

fn percent_decode(input: &str) -> String {
    let mut output = Vec::new();
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => output.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                if let (Some(high), Some(low)) = (
                    (bytes[index + 1] as char).to_digit(16),
                    (bytes[index + 2] as char).to_digit(16),
                ) {
                    output.push(((high << 4) | low) as u8);
                    index += 2;
                } else {
                    output.push(b'%');
                }
            }
            byte => output.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn query_text(uri: &str, key: &str) -> Option<String> {
    uri.split('?').nth(1)?.split('&').find_map(|pair| {
        let mut parts = pair.splitn(2, '=');
        if parts.next()?.eq_ignore_ascii_case(key) {
            parts.next().map(percent_decode)
        } else {
            None
        }
    })
}

fn parse_duration(uri: &str) -> u32 {
    let hours = query_value(uri, "hh").unwrap_or(0).min(23);
    let minutes = query_value(uri, "mm").unwrap_or(0).min(59);
    hours * 3600 + minutes * 60
}

fn parse_extra_pulse_count(uri: &str) -> u32 {
    let hours = query_value(uri, "hh").unwrap_or(0).min(23);
    let minutes = query_value(uri, "mm").unwrap_or(0).min(59);
    hours * 60 + minutes
}

fn send_text(
    req: esp_idf_svc::http::server::Request<&mut esp_idf_svc::http::server::EspHttpConnection>,
    status: u16,
    content_type: &str,
    body: &str,
) -> anyhow::Result<()> {
    let mut resp = req.into_response(status, Some("OK"), &[
        ("Content-Type", content_type),
        ("Cache-Control", "no-store"),
        ("Connection", "close"),
    ])?;
    resp.write_all(body.as_bytes())?;
    Ok(())
}

fn send_redirect(
    req: esp_idf_svc::http::server::Request<&mut esp_idf_svc::http::server::EspHttpConnection>,
) -> anyhow::Result<()> {
    let uri = req.uri();
    let safe_uri = if uri.starts_with("/wifi/save?") {
        "/wifi/save?ssid=<redacted>&password=<redacted>"
    } else {
        uri
    };
    log::info!("HTTP captive redirect {}", safe_uri);
    let mut resp = req.into_response(302, Some("Found"), &[
        ("Location", "http://192.168.4.1/"),
        ("Cache-Control", "no-store"),
        ("Connection", "close"),
    ])?;
    resp.write_all(b"")?;
    Ok(())
}

fn start_captive_dns() {
    thread::Builder::new()
        .stack_size(8192)
        .spawn(|| {
            let socket = match UdpSocket::bind(("0.0.0.0", 53)) {
                Ok(socket) => socket,
                Err(error) => {
                    log::error!("Failed to start captive DNS on port 53: {}", error);
                    return;
                }
            };
            log::info!("Captive DNS listening on port 53");

            let mut request = [0u8; 512];
            loop {
                let Ok((length, source)) = socket.recv_from(&mut request) else {
                    continue;
                };
                if length < 12 {
                    continue;
                }

                let mut response = Vec::with_capacity(length + 16);
                response.extend_from_slice(&request[..length]);
                if response.len() >= 12 {
                    response[2] = 0x81;
                    response[3] = 0x80;
                    response[6..8].copy_from_slice(&1u16.to_be_bytes());
                    response[8..10].copy_from_slice(&0u16.to_be_bytes());
                    response[10..12].copy_from_slice(&0u16.to_be_bytes());
                }

                let question_end = match find_dns_question_end(&request[..length]) {
                    Some(end) => end,
                    None => continue,
                };
                response.truncate(question_end);
                response.extend_from_slice(&[0xc0, 0x0c]);
                response.extend_from_slice(&[0x00, 0x01]);
                response.extend_from_slice(&[0x00, 0x01]);
                response.extend_from_slice(&0u32.to_be_bytes());
                response.extend_from_slice(&4u16.to_be_bytes());
                response.extend_from_slice(&AP_IP.octets());

                let _ = socket.send_to(&response, source);
            }
        })
        .ok();
}

fn find_dns_question_end(packet: &[u8]) -> Option<usize> {
    if packet.len() < 12 {
        return None;
    }
    let mut offset = 12;
    loop {
        if offset >= packet.len() {
            return None;
        }
        let label_length = packet[offset] as usize;
        offset += 1;
        if label_length == 0 {
            break;
        }
        if label_length & 0xc0 != 0 || offset + label_length > packet.len() {
            return None;
        }
        offset += label_length;
    }
    if offset + 4 > packet.len() {
        None
    } else {
        Some(offset + 4)
    }
}

const INDEX_HTML: &str = r#"<!doctype html>
<html><head><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Clock Control</title><style>
body{font-family:Arial,sans-serif;max-width:760px;margin:auto;padding:16px;background:#101925;color:#eee}
.card{border:1px solid #40536a;border-radius:8px;padding:12px;margin:10px 0;background:#1a2940}
.ok{color:#7d7}.bad{color:#f77}
button,input{font-size:1em;padding:8px;margin:4px} input{width:70px}
.inactive{color:#f77}.active{color:#7d7}
.wifi-field{display:block;margin:6px 0}
.wifi-field label{display:inline-block;width:120px;text-align:right;margin-right:8px}
.wifi-field input{width:280px;max-width:calc(100% - 140px)}
.header-row{display:flex;align-items:baseline;justify-content:space-between;gap:16px}
.header-row h1{margin:0;font-size:2em}
.header-pulse{font-size:1.8em;font-weight:bold;white-space:nowrap;color:#eee}
.header-pulse .pulse-state.inactive{color:#f77}
.header-pulse .pulse-state.active{color:#7d7}
</style></head><body>
<div class="header-row">
<h1>Clock Control</h1>
<div id="pulse-output" class="header-pulse">Pulse: <span class="pulse-state inactive">Inactive</span></div>
</div>
<div class="card">
<div>Wi-Fi: <span class="ok">Access point connected</span></div>
<div id="wifi-mode">Wi-Fi mode: checking...</div>
<div id="wifi-detail"></div>
<div class="wifi-field"><label for="wifi-ssid">External SSID:</label><input id="wifi-ssid" type="text" maxlength="32"></div>
<div class="wifi-field"><label for="wifi-password">Password:</label><input id="wifi-password" type="password" maxlength="64"></div>
<button onclick="saveWifi()">Save and reconnect</button>
<button onclick="api('/wifi/reconnect')">Reconnect now</button>
<button onclick="api('/wifi/forget')">Forget network</button>
</div>
<div class="card">
<div id="source">Clock source: checking...</div>
<div>Mode: <span id="mode">checking...</span></div>
<div id="remaining"></div>
</div>
<div class="card"><h2>Skip pulses</h2>
<label>Hours <input id="skip-hh" type="number" min="0" max="23" value="0"></label>
<label>Minutes <input id="skip-mm" type="number" min="0" max="59" value="0"></label>
<button id="skip-button" onclick="toggleSkip()">Skip</button>
<div id="skip-status">Not skipping</div>
</div>
<div class="card"><h2>Add extra pulses</h2>
<p>Hours*60 + Minutes extra pulses, starting immediately and repeated every 5 seconds.</p>
<label>Hours <input id="extra-hh" type="number" min="0" max="23" value="0"></label>
<label>Minutes <input id="extra-mm" type="number" min="0" max="59" value="0"></label>
<button id="extra-button" onclick="toggleExtra()">Start</button>
<div id="extra-status">Not adding extra pulses</div>
</div>
<div class="card"><h2>Manual controls</h2>
<button onclick="api('/advance')">Pulse</button>
<button id="pause-button" onclick="togglePause()">Pause</button>
<button onclick="api('/clear')" title="Stop skip mode and extra-pulse mode">Clear timed modes</button>
<p>Clear timed modes stops both skip and extra-pulse scheduling without changing pause.</p>
</div>
<div class="card"><h2>Pulse settings</h2>
<label>Pulse duration (ms) <input id="pulse-duration" type="number" min="250" max="5000" value="1000"></label>
<label>Extra-pulse interval (seconds) <input id="extra-interval" type="number" min="2" max="10" value="5"></label>
<button onclick="savePulseSettings()">Save settings</button>
</div>
<script>
async function api(path){await fetch(path,{cache:'no-store'});update()}
function bounded(id,max){let v=Number(document.getElementById(id).value)||0;return Math.max(0,Math.min(max,v))}
function saveWifi(){
 let ssid=encodeURIComponent(document.getElementById('wifi-ssid').value.trim());
 let password=encodeURIComponent(document.getElementById('wifi-password').value);
 api('/wifi/save?ssid='+ssid+'&password='+password);
}
function savePulseSettings(){
 let pulse=bounded('pulse-duration',5000);
 let interval=bounded('extra-interval',10);
 api('/settings/save?pulse_ms='+pulse+'&interval_s='+interval);
}
let skipActive=false,extraActive=false,paused=false;
function toggleSkip(){api(skipActive?'/stop-skip':'/skip?hh='+bounded('skip-hh',23)+'&mm='+bounded('skip-mm',59))}
function toggleExtra(){api(extraActive?'/stop-extra':'/extra?hh='+bounded('extra-hh',23)+'&mm='+bounded('extra-mm',59))}
function togglePause(){api(paused?'/resume':'/pause')}
async function update(){
 try{let r=await fetch('/api/status',{cache:'no-store'});let s=await r.json();
 document.getElementById('source').innerHTML='Clock source: <span class="'+(s.clock_source==='DS3231'?'ok':'bad')+'">'+s.clock_source+'</span>';
 document.getElementById('mode').textContent=s.mode;
 let pulse=document.getElementById('pulse-output');pulse.innerHTML=s.relay_active?'Pulse: <span class="pulse-state active">Active</span>':'Pulse: <span class="pulse-state inactive">Inactive</span>';
 document.getElementById('remaining').textContent='Total pulses: '+s.pulse_count;
 document.getElementById('wifi-mode').textContent='Wi-Fi mode: '+s.wifi_mode;
 document.getElementById('wifi-detail').textContent=s.station_ssid
  ?'Saved SSID: '+s.station_ssid+(s.station_password_set?'  Password: <hidden>':'')+(s.station_ip?'  Station IP: '+s.station_ip:'')
  :'No Station network configured';
 if(s.station_ssid){document.getElementById('wifi-ssid').value=s.station_ssid}
 document.getElementById('wifi-password').value='';
 document.getElementById('wifi-password').placeholder=s.station_password_set?'<hidden>':'';
 document.getElementById('pulse-duration').value=s.pulse_duration_ms;
 document.getElementById('extra-interval').value=s.extra_interval_seconds;
 skipActive=s.skip_remaining>0;document.getElementById('skip-button').textContent=skipActive?'Stop':'Skip';
 extraActive=s.extra_remaining>0;document.getElementById('extra-button').textContent=extraActive?'Stop':'Start';
 paused=s.paused;document.getElementById('pause-button').textContent=paused?'Resume':'Pause';
 let skipped=s.skip_total>s.skip_remaining?s.skip_total-s.skip_remaining:0;
 document.getElementById('skip-status').textContent=skipActive?'Skipping '+skipped+'/'+s.skip_total+' seconds':'Not skipping';
 let extraGenerated=s.extra_total>s.extra_remaining?s.extra_total-s.extra_remaining:0;
 document.getElementById('extra-status').textContent=extraActive?'Adding '+extraGenerated+'/'+s.extra_total+' pulses':'Not adding extra pulses';
 }catch(e){document.getElementById('source').textContent='Clock source: unavailable'}
}
setInterval(update,500);update();
</script></body></html>"#;

fn main() -> Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    let peripherals = Peripherals::take()?;
    let mut relay = PinDriver::output(peripherals.pins.gpio5)?;
    relay.set_low()?;
    let pulse_button = PinDriver::input(peripherals.pins.gpio4, Pull::Up)?;

    let i2c_config = I2cConfig::new().baudrate(100.kHz().into());
    let mut i2c = I2cDriver::new(
        peripherals.i2c0,
        peripherals.pins.gpio8,
        peripherals.pins.gpio9,
        &i2c_config,
    )?;

    let sys_loop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;
    let wifi_storage = EspNvs::new(nvs.clone(), "clock_wifi", true)?;
    let mut ssid_buffer = [0u8; 33];
    let mut password_buffer = [0u8; 65];
    let stored_ssid = wifi_storage
        .get_str("ssid", &mut ssid_buffer)?
        .map(str::to_owned);
    let stored_password = wifi_storage
        .get_str("password", &mut password_buffer)?
        .map(str::to_owned);
    let settings_storage = EspNvs::new(nvs.clone(), "clock_settings", true)?;
    let pulse_duration_ms = match settings_storage
        .get_i64("pulse_ms")
        .ok()
        .flatten()
    {
        Some(value) => (value as u64).clamp(MIN_PULSE_DURATION_MS, MAX_PULSE_DURATION_MS),
        None => DEFAULT_PULSE_DURATION_MS,
    };
    let extra_interval_seconds = match settings_storage
        .get_i64("interval_s")
        .ok()
        .flatten()
    {
        Some(value) => (value as u32).clamp(
            MIN_EXTRA_INTERVAL_SECONDS,
            MAX_EXTRA_INTERVAL_SECONDS,
        ),
        None => DEFAULT_EXTRA_INTERVAL_SECONDS,
    };
    let wifi_runtime = Arc::new(Mutex::new(WifiRuntime::new(
        stored_ssid.clone(),
        stored_password.clone(),
    )));

    let wifi_driver = WifiDriver::new(peripherals.modem, sys_loop.clone(), Some(nvs))?;
    let ap_netif = EspNetif::new_with_conf(&NetifConfiguration {
        ip_configuration: Some(IpConfiguration::Router(RouterConfiguration {
            subnet: Subnet {
                gateway: AP_IP,
                mask: Mask(24),
            },
            dhcp_enabled: true,
            dns: Some(AP_IP),
            secondary_dns: None,
        })),
        ..NetifConfiguration::wifi_default_router()
    })?;
    let esp_wifi = EspWifi::wrap_all(
        wifi_driver,
        EspNetif::new(NetifStack::Sta)?,
        ap_netif,
    )?;
    let mut wifi = BlockingWifi::wrap(
        esp_wifi,
        sys_loop,
    )?;

    wifi.set_configuration(&Configuration::AccessPoint(AccessPointConfiguration {
        ssid: "ClockControl".try_into().unwrap(),
        ssid_hidden: false,
        auth_method: AuthMethod::None,
        password: "".try_into().unwrap(),
        channel: 1,
        max_connections: 4,
        ..Default::default()
    }))?;
    wifi.start()?;
    wifi.wait_netif_up()?;
    start_captive_dns();
    match wifi.wifi().ap_netif().get_ip_info() {
        Ok(ip_info) => log::info!("ClockControl AP IP: {}", ip_info.ip),
        Err(error) => log::warn!("Could not read ClockControl AP IP: {}", error),
    }

    let mac = wifi.wifi().get_mac(WifiDeviceId::Ap)?;
    let ssid = format!("ClockControl_{:02X}{:02X}", mac[4], mac[5]);
    let ap_config_value = AccessPointConfiguration {
        ssid: ssid.as_str().try_into().unwrap(),
        ssid_hidden: false,
        auth_method: AuthMethod::None,
        password: "".try_into().unwrap(),
        channel: 1,
        max_connections: 4,
        ..Default::default()
    };
    if let (Some(station_ssid), Some(station_password)) =
        (stored_ssid.as_deref(), stored_password.as_deref())
    {
        wifi.set_configuration(&Configuration::Mixed(
            ClientConfiguration {
                ssid: station_ssid.try_into().unwrap(),
                bssid: None,
                auth_method: if station_password.is_empty() {
                    AuthMethod::None
                } else {
                    AuthMethod::WPA2Personal
                },
                password: station_password.try_into().unwrap(),
                channel: None,
                ..Default::default()
            },
            ap_config_value,
        ))?;
        wifi.wifi_mut().connect()?;
        log::info!("Attempting Station connection to {}", station_ssid);
        wifi_runtime.lock().unwrap().retry_attempts = 1;
        wifi_runtime.lock().unwrap().next_retry =
            Some(Instant::now() + Duration::from_secs(60));
    } else {
        wifi.set_configuration(&Configuration::AccessPoint(ap_config_value))?;
    }
    log::info!("ClockControl Wi-Fi access point: {}", ssid);
    log::info!("ClockControl hostname: {}.local", ssid);

    let mut mdns = EspMdns::take()?;
    mdns.set_hostname(&ssid)?;
    mdns.set_instance_name(&ssid)?;
    mdns.add_service(
        Some(ssid.as_str()),
        "_http",
        "_tcp",
        80,
        &[("path", "/")],
    )?;
    core::mem::forget(mdns);

    let initial_ds3231 = read_ds3231(&mut i2c).is_ok();
    let state = Arc::new(Mutex::new(ControlState::new(if initial_ds3231 {
        ClockSource::Ds3231
    } else {
        log::warn!("DS3231 not found; starting simulation mode");
        ClockSource::Simulation
    }, pulse_duration_ms, extra_interval_seconds)));

    let mut server = EspHttpServer::new(&HttpConfig {
        http_port: 80,
        stack_size: 10240,
        max_uri_handlers: 25,
        ..Default::default()
    })?;

    {
        let wifi_runtime = wifi_runtime.clone();
        server.fn_handler("/", Method::Get, move |req| {
            log::info!("HTTP GET {}", req.uri());
            wifi_runtime.lock().unwrap().ui_seen = true;
            send_text(req, 200, "text/html", INDEX_HTML)
        })?;
    }

    for path in [
        "/generate_204",
        "/hotspot-detect.html",
        "/canonical.html",
        "/fwlink",
        "/connecttest.txt",
        "/library/test/success.html",
        "/favicon.ico",
        "/apple-touch-icon.png",
        "/apple-touch-icon-precomposed.png",
    ] {
        server.fn_handler(path, Method::Get, send_redirect)?;
    }

    {
        let state = state.clone();
        let wifi_runtime = wifi_runtime.clone();
        server.fn_handler("/api/status", Method::Get, move |req| {
            let state = state.lock().unwrap();
            let mut wifi_runtime = wifi_runtime.lock().unwrap();
            wifi_runtime.ui_seen = true;
            let source = match state.clock_source {
                ClockSource::Ds3231 => "DS3231",
                ClockSource::Simulation => "ESP32 simulation",
                ClockSource::Stopped => "Stopped - reboot required",
            };
            let mode = if state.paused {
                "Paused"
            } else if state.rtc_lost {
                "RTC disconnected"
            } else if state.skip_remaining > 0 {
                "Skipping pulses"
            } else if state.extra_remaining > 0 {
                "Extra pulses"
            } else {
                "Regular 1 ppm"
            };
            let wifi_mode = if wifi_runtime.station_connected {
                "Station"
            } else if wifi_runtime.station_ssid.is_some() {
                "AP + Station connecting"
            } else {
                "AP"
            };
            let station_ssid = wifi_runtime
                .station_ssid
                .as_deref()
                .unwrap_or("")
                .replace('\\', "\\\\")
                .replace('"', "\\\"");
            let station_ip = wifi_runtime
                .station_ip
                .map(|ip| ip.to_string())
                .unwrap_or_default();
            let station_password_set = wifi_runtime
                .station_password
                .as_ref()
                .is_some_and(|password| !password.is_empty());
            let body = format!(
                "{{\"clock_source\":\"{}\",\"mode\":\"{}\",\"relay_active\":{},\"skip_remaining\":{},\"skip_total\":{},\"extra_remaining\":{},\"extra_total\":{},\"pulse_count\":{},\"paused\":{},\"wifi_mode\":\"{}\",\"station_ssid\":\"{}\",\"station_password_set\":{},\"station_ip\":\"{}\",\"pulse_duration_ms\":{},\"extra_interval_seconds\":{}}}",
                source,
                mode,
                state.relay_active,
                state.skip_remaining,
                state.skip_total,
                state.extra_remaining,
                state.extra_total,
                state.pulse_count,
                state.paused,
                wifi_mode,
                station_ssid,
                station_password_set,
                station_ip,
                state.pulse_duration_ms,
                state.extra_interval_seconds
            );
            send_text(req, 200, "application/json", &body)
        })?;
    }

    macro_rules! action_handler {
        ($path:expr, $method:expr, $action:expr) => {{
            let state = state.clone();
            server.fn_handler($path, $method, move |req| {
                log::info!("HTTP GET {}", req.uri());
                $action(&state, req.uri());
                send_redirect(req)
            })?;
        }};
    }

    action_handler!("/pause", Method::Get, |state: &Arc<Mutex<ControlState>>, _: &str| {
        let mut state = state.lock().unwrap();
        state.paused = true;
        state.clear_pulses();
        log::info!("Pulse generation paused");
    });
    action_handler!("/resume", Method::Get, |state: &Arc<Mutex<ControlState>>, _: &str| {
        let mut state = state.lock().unwrap();
        state.paused = false;
        log::info!("Pulse generation resumed");
    });
    action_handler!("/advance", Method::Get, |state: &Arc<Mutex<ControlState>>, _: &str| {
        let mut state = state.lock().unwrap();
        if !state.advance_manual_pulse() && state.paused {
            log::warn!("Manual advance blocked while paused");
        } else if state.rtc_lost {
            log::warn!("Manual advance blocked until reboot; DS3231 is disconnected");
        }
    });
    action_handler!("/clear", Method::Get, |state: &Arc<Mutex<ControlState>>, _: &str| {
        let mut state = state.lock().unwrap();
        state.skip_remaining = 0;
        state.skip_total = 0;
        state.extra_remaining = 0;
        state.extra_total = 0;
        state.extra_tick = 0;
        state.clear_pulses();
        log::info!("Timed pulse modes cleared");
    });
    action_handler!("/stop-skip", Method::Get, |state: &Arc<Mutex<ControlState>>, _: &str| {
        let mut state = state.lock().unwrap();
        state.skip_remaining = 0;
        state.skip_total = 0;
        log::info!("Skip mode stopped");
    });
    action_handler!("/stop-extra", Method::Get, |state: &Arc<Mutex<ControlState>>, _: &str| {
        let mut state = state.lock().unwrap();
        state.extra_remaining = 0;
        state.extra_total = 0;
        state.extra_tick = 0;
        log::info!("Extra-pulse mode stopped");
    });
    {
        let state = state.clone();
        server.fn_handler("/settings/save", Method::Get, move |req| {
            let pulse_ms = query_value(req.uri(), "pulse_ms")
                .unwrap_or(DEFAULT_PULSE_DURATION_MS as u32)
                .clamp(MIN_PULSE_DURATION_MS as u32, MAX_PULSE_DURATION_MS as u32) as u64;
            let interval_s = query_value(req.uri(), "interval_s")
                .unwrap_or(DEFAULT_EXTRA_INTERVAL_SECONDS)
                .clamp(MIN_EXTRA_INTERVAL_SECONDS, MAX_EXTRA_INTERVAL_SECONDS);

            let mut state = state.lock().unwrap();
            state.pulse_duration_ms = pulse_ms;
            state.extra_interval_seconds = interval_s;
            state.extra_tick = 0;
            drop(state);

            let result = (|| -> anyhow::Result<()> {
                let partition = EspDefaultNvsPartition::take()?;
                let storage = EspNvs::new(partition, "clock_settings", true)?;
                storage.set_i64("pulse_ms", pulse_ms as i64)?;
                storage.set_i64("interval_s", interval_s as i64)?;
                Ok(())
            })();

            match result {
                Ok(_) => {
                    log::info!(
                        "Pulse settings saved: {} ms, extra interval {} s",
                        pulse_ms,
                        interval_s
                    );
                    send_redirect(req)
                }
                Err(error) => {
                    log::error!("Failed to save pulse settings: {}", error);
                    send_text(req, 500, "text/plain", "Failed to save pulse settings")
                }
            }
        })?;
    }
    {
        let wifi_runtime = wifi_runtime.clone();
        server.fn_handler("/wifi/save", Method::Get, move |req| {
            let ssid = query_text(req.uri(), "ssid").unwrap_or_default();
            let password = query_text(req.uri(), "password").unwrap_or_default();
            if ssid.is_empty() {
                send_text(req, 400, "text/plain", "SSID is required")
            } else {
                let mut runtime = wifi_runtime.lock().unwrap();
                runtime.save_credentials = Some((ssid, password));
                runtime.ui_seen = true;
                runtime.retry_attempts = 0;
                runtime.next_retry = None;
                send_redirect(req)
            }
        })?;
    }
    {
        let wifi_runtime = wifi_runtime.clone();
        server.fn_handler("/wifi/reconnect", Method::Get, move |req| {
            let mut runtime = wifi_runtime.lock().unwrap();
            runtime.reconnect_requested = true;
            runtime.retry_attempts = 0;
            runtime.next_retry = None;
            runtime.ui_seen = true;
            log::info!("Manual Station reconnect requested");
            send_redirect(req)
        })?;
    }
    {
        let wifi_runtime = wifi_runtime.clone();
        server.fn_handler("/wifi/forget", Method::Get, move |req| {
            let mut runtime = wifi_runtime.lock().unwrap();
            runtime.forget_credentials = true;
            runtime.station_ssid = None;
            runtime.station_password = None;
            runtime.station_connected = false;
            runtime.station_ip = None;
            runtime.ui_seen = true;
            runtime.retry_attempts = 0;
            runtime.next_retry = None;
            log::info!("Forget Station network requested");
            send_redirect(req)
        })?;
    }
    action_handler!("/skip", Method::Get, |state: &Arc<Mutex<ControlState>>, uri: &str| {
        let seconds = parse_duration(uri).min(MAX_TIMED_SECONDS);
        let mut state = state.lock().unwrap();
        state.extra_remaining = 0;
        state.extra_tick = 0;
        state.skip_remaining = seconds;
        state.skip_total = seconds;
        log::info!("Skip mode set for {} seconds", seconds);
    });
    action_handler!("/extra", Method::Get, |state: &Arc<Mutex<ControlState>>, uri: &str| {
        let pulse_count = parse_extra_pulse_count(uri).min(MAX_EXTRA_PULSES);
        let mut state = state.lock().unwrap();
        state.skip_remaining = 0;
        state.extra_tick = 0;
        if pulse_count > 0 {
            state.extra_remaining = pulse_count.saturating_sub(1);
            state.extra_total = pulse_count;
            state.advance_pulse();
        } else {
            state.extra_remaining = 0;
            state.extra_total = 0;
        }
        if state.paused {
            log::warn!("Extra-pulse mode set for {} pulses; waiting for resume", pulse_count);
        } else if state.rtc_lost {
            log::warn!("Extra-pulse mode set for {} pulses; pulses stopped until reboot", pulse_count);
        } else {
            log::info!("Extra-pulse mode set for {} pulses; immediate pulse scheduled", pulse_count);
        }
    });

    log::info!("ClockControl HTTP server listening on http://192.168.4.1/");

    let mut last_poll = Instant::now();
    let mut simulation_elapsed = 0u32;
    let mut rtc_last_minute = None;
    let mut ds3231_failure_count = 0u32;
    let mut relay_was_active = false;
    let mut button_last_level = pulse_button.is_high();
    let mut button_confirmed_closed = false;
    let mut button_stable_since = Instant::now();
    let mut logged_station_state: Option<(bool, Option<Ipv4Addr>)> = None;

    loop {
        FreeRtos::delay_ms(100);

        let button_level = pulse_button.is_high();
        if button_level == button_last_level {
            if !button_level
                && button_stable_since.elapsed() >= Duration::from_millis(40)
                && !button_confirmed_closed
            {
                button_confirmed_closed = true;
                let mut state_guard = state.lock().unwrap();
                if state_guard.advance_manual_pulse() {
                    log::info!("GPIO4 pulse button triggered a pulse");
                } else if state_guard.paused {
                    log::warn!("GPIO4 pulse blocked while paused");
                } else if state_guard.rtc_lost {
                    log::warn!("GPIO4 pulse blocked until reboot; DS3231 is disconnected");
                }
            }
        } else {
            button_last_level = button_level;
            button_stable_since = Instant::now();
            if button_level {
                button_confirmed_closed = false;
            }
        }

        let station_connected = wifi.wifi().is_connected().unwrap_or(false);
        let station_ip = if station_connected {
            wifi.wifi()
                .sta_netif()
                .get_ip_info()
                .ok()
                .map(|ip_info| ip_info.ip)
        } else {
            None
        };
        let station_state = (station_connected, station_ip);
        if logged_station_state != Some(station_state) {
            if let Some(ssid) = wifi_runtime
                .lock()
                .unwrap()
                .station_ssid
                .clone()
            {
                if station_connected {
                    if let Some(ip) = station_ip {
                        log::info!(
                            "Station connected to SSID {} with DHCP address {}",
                            ssid,
                            ip
                        );
                    } else {
                        log::info!("Station connected to SSID {}", ssid);
                    }
                } else {
                    log::info!(
                        "Station disconnected or connecting to SSID {}; AP remains available",
                        ssid
                    );
                }
            } else {
                log::info!("Station mode disabled; local AP remains available");
            }
            logged_station_state = Some(station_state);
        }
        {
            let mut runtime = wifi_runtime.lock().unwrap();
            runtime.station_connected = station_connected;
            runtime.station_ip = station_ip;

            if runtime.forget_credentials {
                runtime.forget_credentials = false;
                let _ = wifi_storage.remove("ssid");
                let _ = wifi_storage.remove("password");
                let _ = wifi.set_configuration(&Configuration::AccessPoint(
                    ap_configuration(ssid.as_str()),
                ));
                let _ = wifi.wifi_mut().disconnect();
                runtime.station_ssid = None;
                runtime.station_password = None;
                runtime.next_retry = None;
                runtime.retry_attempts = 0;
            } else if let Some((station_ssid, station_password)) =
                runtime.save_credentials.take()
            {
                if wifi_storage.set_str("ssid", &station_ssid).is_ok()
                    && wifi_storage
                        .set_str("password", &station_password)
                        .is_ok()
                {
                    log::info!(
                        "Saved Station credentials and attempting to connect to SSID {}",
                        station_ssid
                    );
                    runtime.station_ssid = Some(station_ssid.clone());
                    runtime.station_password = Some(station_password.clone());
                    runtime.retry_attempts = 1;
                    runtime.next_retry =
                        Some(Instant::now() + Duration::from_secs(60));
                    let auth_method = if station_password.is_empty() {
                        AuthMethod::None
                    } else {
                        AuthMethod::WPA2Personal
                    };
                    let _ = wifi.set_configuration(&Configuration::Mixed(
                        ClientConfiguration {
                            ssid: station_ssid.as_str().try_into().unwrap(),
                            bssid: None,
                            auth_method,
                            password: station_password.as_str().try_into().unwrap(),
                            channel: None,
                            ..Default::default()
                        },
                        ap_configuration(ssid.as_str()),
                    ));
                    let _ = wifi.wifi_mut().connect();
                }
            } else if runtime.reconnect_requested {
                runtime.reconnect_requested = false;
                if let (Some(station_ssid), Some(station_password)) = (
                    runtime.station_ssid.clone(),
                    runtime.station_password.clone(),
                ) {
                    runtime.retry_attempts = 1;
                    runtime.next_retry =
                        Some(Instant::now() + Duration::from_secs(60));
                    let auth_method = if station_password.is_empty() {
                        AuthMethod::None
                    } else {
                        AuthMethod::WPA2Personal
                    };
                    let _ = wifi.set_configuration(&Configuration::Mixed(
                        ClientConfiguration {
                            ssid: station_ssid.as_str().try_into().unwrap(),
                            bssid: None,
                            auth_method,
                            password: station_password.as_str().try_into().unwrap(),
                            channel: None,
                            ..Default::default()
                        },
                        ap_configuration(ssid.as_str()),
                    ));
                    let _ = wifi.wifi_mut().connect();
                }
            }

            if !runtime.ui_seen
                && !runtime.station_connected
                && runtime.station_ssid.is_some()
            {
                if let Some(next_retry) = runtime.next_retry {
                    if Instant::now() >= next_retry {
                        runtime.retry_attempts =
                            runtime.retry_attempts.saturating_add(1);
                        runtime.next_retry = Some(Instant::now()
                            + Duration::from_secs(if runtime.retry_attempts <= 10 {
                                60
                            } else {
                                600
                            }));
                        if let (Some(station_ssid), Some(station_password)) = (
                            runtime.station_ssid.clone(),
                            runtime.station_password.clone(),
                        ) {
                            let auth_method = if station_password.is_empty() {
                                AuthMethod::None
                            } else {
                                AuthMethod::WPA2Personal
                            };
                            let _ = wifi.set_configuration(&Configuration::Mixed(
                                ClientConfiguration {
                                    ssid: station_ssid.as_str().try_into().unwrap(),
                                    bssid: None,
                                    auth_method,
                                    password: station_password.as_str().try_into().unwrap(),
                                    channel: None,
                                    ..Default::default()
                                },
                                ap_configuration(ssid.as_str()),
                            ));
                            let _ = wifi.wifi_mut().connect();
                            log::info!(
                                "Retrying Station connection; attempt {}",
                                runtime.retry_attempts
                            );
                        }
                    }
                }
            }
        }

        if last_poll.elapsed() >= Duration::from_secs(1) {
            last_poll = Instant::now();

            let mut state_guard = state.lock().unwrap();
            if !state_guard.paused && state_guard.skip_remaining > 0 {
                state_guard.skip_remaining -= 1;
            }
            if !state_guard.paused && state_guard.extra_remaining > 0 {
                state_guard.extra_tick += 1;
                if state_guard.extra_tick >= state_guard.extra_interval_seconds {
                    state_guard.extra_tick = 0;
                    state_guard.advance_pulse();
                    state_guard.extra_remaining -= 1;
                }
            }
            drop(state_guard);

            match read_ds3231(&mut i2c) {
                Ok((hours, minutes, seconds)) => {
                    ds3231_failure_count = 0;
                    let mut state_guard = state.lock().unwrap();
                    if state_guard.rtc_lost {
                        continue;
                    }
                    state_guard.clock_source = ClockSource::Ds3231;
                    if seconds == 0 {
                        let minute = hours * 60 + minutes;
                        if rtc_last_minute != Some(minute) {
                            rtc_last_minute = Some(minute);
                            if state_guard.skip_remaining == 0 && !state_guard.paused {
                                state_guard.advance_pulse();
                            }
                        }
                    }
                }
                Err(error) => {
                    ds3231_failure_count = ds3231_failure_count.saturating_add(1);
                    let mut state_guard = state.lock().unwrap();
                    if state_guard.clock_source == ClockSource::Ds3231 {
                        if ds3231_failure_count >= 3 {
                            state_guard.rtc_lost = true;
                            state_guard.clock_source = ClockSource::Stopped;
                            state_guard.clear_pulses();
                            log::error!("DS3231 lost: stopping all pulses until reboot: {}", error);
                        }
                    } else if state_guard.clock_source == ClockSource::Simulation {
                        simulation_elapsed = simulation_elapsed.saturating_add(1);
                        if simulation_elapsed >= 60 {
                            simulation_elapsed = 0;
                            if state_guard.skip_remaining == 0 && !state_guard.paused {
                                state_guard.advance_pulse();
                            }
                        }
                    }
                }
            }
        }

        let now = Instant::now();
        let mut state_guard = state.lock().unwrap();
        while let Some((start, end)) = state_guard.pulses.front() {
            if now < *start {
                break;
            }
            if now < *end {
                state_guard.relay_active = true;
                break;
            }
            state_guard.pulses.pop_front();
        }
        if state_guard.pulses.front().is_none() {
            state_guard.relay_active = false;
        }

        let relay_active = state_guard.relay_active;
        let total_pulses = state_guard.pulse_count;
        drop(state_guard);
        if relay_active {
            if !relay_was_active {
                log::info!(
                    "Pulse output Active; total pulses generated: {}",
                    total_pulses
                );
                relay_was_active = true;
            }
            relay.set_high()?;
        } else {
            if relay_was_active {
                relay_was_active = false;
            }
            relay.set_low()?;
        }
    }
}