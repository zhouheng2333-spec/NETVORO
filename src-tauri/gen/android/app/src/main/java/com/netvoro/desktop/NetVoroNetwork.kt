package com.netvoro.desktop

import android.content.ContentValues
import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.ScanResult
import android.net.wifi.WifiInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.util.Base64
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.Inet4Address
import java.net.NetworkInterface

object NetVoroNetwork {
  private const val UNKNOWN_WIFI = "未知（需授予定位/附近设备权限并开启系统定位）"

  private data class WifiSnapshot(
    val json: JSONObject,
    val linkSpeedBps: Long,
  )

  @JvmStatic
  fun snapshotJson(context: Context): String {
    return try {
      snapshot(context)
    } catch (t: Throwable) {
      Log.e("NetVoroNetwork", "snapshotJson failed", t)
      throw t
    }
  }

  private fun snapshot(context: Context): String {
    val connectivity = context.getSystemService(ConnectivityManager::class.java) ?: return "[]"
    val network = connectivity.activeNetwork ?: return "[]"
    val capabilities = connectivity.getNetworkCapabilities(network) ?: return "[]"
    val properties = connectivity.getLinkProperties(network) ?: return "[]"

    val interfaceName = properties.interfaceName.orEmpty()
    val kind = when {
      capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
      capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
      else -> "other"
    }
    val wifi = if (kind == "wifi") readWifi(context) else null
    val linkSpeedBps = wifi?.linkSpeedBps?.takeIf { it > 0 }
      ?: capabilities.linkDownstreamBandwidthKbps.takeIf { it > 0 }?.toLong()?.times(1_000)
      ?: 0

    val ipv4 = JSONArray()
    properties.linkAddresses.forEach { entry ->
      val address = entry.address as? Inet4Address ?: return@forEach
      ipv4.put(JSONObject()
        .put("address", address.hostAddress.orEmpty())
        .put("prefix_len", entry.prefixLength)
        .put("is_apipa", address.isLinkLocalAddress))
    }

    val gateways = linkedSetOf<String>()
    properties.routes.forEach { route ->
      if (route.isDefaultRoute) {
        (route.gateway as? Inet4Address)?.hostAddress?.let(gateways::add)
      }
    }

    val dns = linkedSetOf<String>()
    properties.dnsServers.forEach { server ->
      (server as? Inet4Address)?.hostAddress?.let(dns::add)
    }

    val adapter = JSONObject()
      .put("id", interfaceName.ifEmpty { network.toString() })
      .put("name", interfaceName.ifEmpty { kind })
      .put("description", if (interfaceName.isEmpty()) "Android 活动网络" else "Android 活动网络 ($interfaceName)")
      .put("kind", kind)
      .put("if_index", interfaceIndex(interfaceName))
      .put("up", true)
      .put("dhcp", true)
      .put("ipv4", ipv4)
      .put("gateways", stringsJson(gateways))
      .put("dns", stringsJson(dns))
      .put("dns_static", false)
      .put("link_speed_bps", linkSpeedBps)
      .put("mac", "")
      .put("wifi", wifi?.json ?: JSONObject.NULL)

    return JSONArray().put(adapter).toString()
  }

  private fun readWifi(context: Context): WifiSnapshot? {
    return try {
      val manager = context.applicationContext.getSystemService(WifiManager::class.java) ?: return null
      val info = manager.connectionInfo ?: return null
      val rawSsid = info.ssid.orEmpty().removeSurrounding("\"")
      val ssid = if (rawSsid.isBlank() || rawSsid == "<unknown ssid>") UNKNOWN_WIFI else rawSsid
      val rawBssid = info.bssid.orEmpty()
      val bssid = if (rawBssid.isBlank() || rawBssid == "02:00:00:00:00:00") {
        UNKNOWN_WIFI
      } else {
        rawBssid.uppercase()
      }

      val linkMbps = info.linkSpeed.takeIf { it > 0 } ?: 0
      val rxMbps = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        info.rxLinkSpeedMbps.takeIf { it > 0 } ?: linkMbps
      } else {
        linkMbps
      }
      val txMbps = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        info.txLinkSpeedMbps.takeIf { it > 0 } ?: linkMbps
      } else {
        linkMbps
      }
      val phy = phyName(info)
      val band = frequencyBand(info.frequency)
      val phyLabel = if (band.isEmpty()) phy else "$phy · $band"

      WifiSnapshot(
        JSONObject()
          .put("ssid", ssid)
          .put("bssid", bssid)
          .put("signal", signalPercent(manager, info.rssi))
          .put("rssi_dbm", info.rssi)
          .put("rx_bps", rxMbps.toLong() * 1_000_000)
          .put("tx_bps", txMbps.toLong() * 1_000_000)
          .put("phy", phyLabel)
          .put("profile", ssid),
        linkMbps.toLong() * 1_000_000,
      )
    } catch (_: SecurityException) {
      WifiSnapshot(unknownWifiJson(), 0)
    }
  }

  private fun unknownWifiJson(): JSONObject {
    return JSONObject()
      .put("ssid", UNKNOWN_WIFI)
      .put("bssid", UNKNOWN_WIFI)
      .put("signal", 0)
      .put("rssi_dbm", 0)
      .put("rx_bps", 0)
      .put("tx_bps", 0)
      .put("phy", "未授权，无法读取 PHY")
      .put("profile", UNKNOWN_WIFI)
  }

  @JvmStatic
  fun savePngToGallery(context: Context, base64Data: String, displayName: String): String {
    val bytes = Base64.decode(base64Data, Base64.DEFAULT)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      val resolver = context.contentResolver
      val values = ContentValues().apply {
        put(MediaStore.Images.Media.DISPLAY_NAME, displayName)
        put(MediaStore.Images.Media.MIME_TYPE, "image/png")
        put(MediaStore.Images.Media.RELATIVE_PATH, "Pictures/NETVORO")
        put(MediaStore.Images.Media.IS_PENDING, 1)
      }
      val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
        ?: throw IOException("无法在相册中创建图片")
      try {
        val stream = resolver.openOutputStream(uri)
          ?: throw IOException("无法写入相册图片")
        stream.use { it.write(bytes) }
      } catch (t: Throwable) {
        resolver.delete(uri, null, null)
        throw t
      }
      values.clear()
      values.put(MediaStore.Images.Media.IS_PENDING, 0)
      resolver.update(uri, values, null, null)
      return "Pictures/NETVORO/$displayName"
    }
    val dir = File(context.getExternalFilesDir(Environment.DIRECTORY_PICTURES), "NETVORO")
    if (!dir.exists() && !dir.mkdirs()) {
      throw IOException("无法创建导出目录")
    }
    val file = File(dir, displayName)
    file.writeBytes(bytes)
    return file.absolutePath
  }

  private fun signalPercent(manager: WifiManager, rssi: Int): Int {
    if (rssi == 0) return 0
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      val maxLevel = manager.maxSignalLevel
      if (maxLevel <= 0) {
        0
      } else {
        (manager.calculateSignalLevel(rssi) * 100 / maxLevel).coerceIn(0, 100)
      }
    } else {
      @Suppress("DEPRECATION")
      WifiManager.calculateSignalLevel(rssi, 101).coerceIn(0, 100)
    }
  }

  private fun phyName(info: WifiInfo): String {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return "802.11（PHY 未知）"
    return when (info.wifiStandard) {
      ScanResult.WIFI_STANDARD_LEGACY -> "802.11a/b/g"
      ScanResult.WIFI_STANDARD_11N -> "802.11n"
      ScanResult.WIFI_STANDARD_11AC -> "802.11ac"
      ScanResult.WIFI_STANDARD_11AX -> "802.11ax"
      ScanResult.WIFI_STANDARD_11AD -> "802.11ad"
      ScanResult.WIFI_STANDARD_11BE -> "802.11be"
      else -> "未知 PHY"
    }
  }

  private fun frequencyBand(frequencyMhz: Int): String {
    return when (frequencyMhz) {
      in 2400..2500 -> "2.4 GHz"
      in 5000..5895 -> "5 GHz"
      in 5925..7125 -> "6 GHz"
      in 57000..71000 -> "60 GHz"
      else -> ""
    }
  }

  private fun interfaceIndex(interfaceName: String): Int {
    if (interfaceName.isEmpty()) return 0
    return try {
      NetworkInterface.getByName(interfaceName)?.index ?: 0
    } catch (_: Exception) {
      0
    }
  }

  private fun stringsJson(values: Collection<String>): JSONArray {
    val json = JSONArray()
    values.forEach(json::put)
    return json
  }
}
