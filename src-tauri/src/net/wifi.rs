use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::collections::HashMap;
#[cfg(windows)]
use windows_sys::core::GUID;
#[cfg(windows)]
use windows_sys::Win32::Foundation::HANDLE;
#[cfg(windows)]
use windows_sys::Win32::NetworkManagement::WiFi::{
    wlan_interface_state_connected, wlan_intf_opcode_current_connection, wlan_intf_opcode_rssi,
    WlanCloseHandle, WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface,
    WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST,
};

/// 单条 Wi-Fi 关联信息，随适配器信息一起下发给前端
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WifiLink {
    pub ssid: String,
    pub bssid: String,
    /// 信号质量 0-100
    pub signal: u32,
    /// 接收信号强度（dBm）；Android 直接取 WifiInfo.rssi，Windows 取 WLAN RSSI 或按质量换算
    #[serde(default)]
    pub rssi_dbm: i32,
    /// 接收速率（bps）
    pub rx_bps: u64,
    /// 发送速率（bps）
    pub tx_bps: u64,
    /// 物理层标准，例如 802.11ac / 802.11ax
    pub phy: String,
    /// 当前使用的配置文件名（通常等于 SSID）
    pub profile: String,
}

/// WLAN 客户端会话：打开一次句柄，可多次查询，Drop 时释放。
/// wlansvc 未运行时 open() 返回 None，调用方按「无 Wi-Fi 信息」降级。
#[cfg(windows)]
pub struct WlanSession {
    handle: HANDLE,
}

#[cfg(windows)]
impl WlanSession {
    pub fn open() -> Option<Self> {
        let mut negotiated: u32 = 0;
        let mut handle: HANDLE = std::ptr::null_mut();
        let rc = unsafe { WlanOpenHandle(2, std::ptr::null(), &mut negotiated, &mut handle) };
        if rc != 0 || handle.is_null() {
            return None;
        }
        Some(Self { handle })
    }

    /// 以适配器 GUID（形如 `{...}`，与 AdapterInfo.id 一致）为键返回已连接的链路
    pub fn links(&self) -> HashMap<String, WifiLink> {
        let mut map = HashMap::new();
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let rc = unsafe { WlanEnumInterfaces(self.handle, std::ptr::null(), &mut list) };
        if rc != 0 || list.is_null() {
            return map;
        }
        unsafe {
            let items = (*list).dwNumberOfItems as usize;
            let infos = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), items);
            for info in infos {
                if info.isState != wlan_interface_state_connected {
                    continue;
                }
                if let Some(link) = self.query_link(&info.InterfaceGuid) {
                    map.insert(guid_string(&info.InterfaceGuid), link);
                }
            }
            WlanFreeMemory(list as *const _);
        }
        map
    }

    unsafe fn query_link(&self, guid: &GUID) -> Option<WifiLink> {
        let mut size: u32 = 0;
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut value_type: i32 = 0;
        let rc = WlanQueryInterface(
            self.handle,
            guid,
            wlan_intf_opcode_current_connection,
            std::ptr::null(),
            &mut size,
            &mut data,
            &mut value_type,
        );
        if rc != 0 || data.is_null() {
            return None;
        }

        let attrs = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
        let assoc = &attrs.wlanAssociationAttributes;
        let ssid_len = (assoc.dot11Ssid.uSSIDLength as usize).min(32);
        let ssid = String::from_utf8_lossy(&assoc.dot11Ssid.ucSSID[..ssid_len])
            .trim()
            .to_string();
        let bssid = assoc
            .dot11Bssid
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":");

        let link = WifiLink {
            ssid,
            bssid,
            signal: assoc.wlanSignalQuality.min(100),
            rssi_dbm: self
                .query_rssi(guid)
                .unwrap_or_else(|| quality_to_dbm(assoc.wlanSignalQuality)),
            rx_bps: assoc.ulRxRate as u64 * 1000,
            tx_bps: assoc.ulTxRate as u64 * 1000,
            phy: phy_name(assoc.dot11PhyType).to_string(),
            profile: wide_array_to_string(&attrs.strProfileName),
        };

        WlanFreeMemory(data as *const _);
        Some(link)
    }

    /// 读取接口当前 RSSI（dBm）；部分驱动不支持该 opcode 时返回 None。
    unsafe fn query_rssi(&self, guid: &GUID) -> Option<i32> {
        let mut size: u32 = 0;
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut value_type: i32 = 0;
        let rc = WlanQueryInterface(
            self.handle,
            guid,
            wlan_intf_opcode_rssi,
            std::ptr::null(),
            &mut size,
            &mut data,
            &mut value_type,
        );
        if rc != 0 || data.is_null() || size < std::mem::size_of::<i32>() as u32 {
            if !data.is_null() {
                WlanFreeMemory(data as *const _);
            }
            return None;
        }
        let dbm = *(data as *const i32);
        WlanFreeMemory(data as *const _);
        Some(dbm)
    }
}

/// Windows 信号质量（0-100）到 dBm 的兜底换算。
pub fn quality_to_dbm(quality: u32) -> i32 {
    (quality.min(100) as i32 / 2) - 100
}

#[cfg(windows)]
impl Drop for WlanSession {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { WlanCloseHandle(self.handle, std::ptr::null()) };
        }
    }
}

#[cfg(windows)]
fn phy_name(phy: i32) -> &'static str {
    match phy {
        4 => "802.11a",
        5 => "802.11b",
        6 => "802.11g",
        7 => "802.11n",
        8 => "802.11ac",
        9 => "802.11ad",
        10 => "802.11ax",
        11 => "802.11be",
        _ => "802.11",
    }
}

#[cfg(windows)]
fn guid_string(guid: &GUID) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        guid.data1,
        guid.data2,
        guid.data3,
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7]
    )
}

#[cfg(windows)]
fn wide_array_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::quality_to_dbm;

    #[test]
    fn quality_maps_to_dbm() {
        assert_eq!(quality_to_dbm(100), -50);
        assert_eq!(quality_to_dbm(60), -70);
        assert_eq!(quality_to_dbm(0), -100);
        assert_eq!(quality_to_dbm(150), -50);
    }
}
