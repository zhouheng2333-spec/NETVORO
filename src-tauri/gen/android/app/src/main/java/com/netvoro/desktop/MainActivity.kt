package com.netvoro.desktop

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.enableEdgeToEdge
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    requestNetworkPermissions()
  }

  private fun requestNetworkPermissions() {
    val required = buildList {
      add(Manifest.permission.ACCESS_FINE_LOCATION)
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        add(Manifest.permission.NEARBY_WIFI_DEVICES)
      }
    }.filter {
      ContextCompat.checkSelfPermission(this, it) != PackageManager.PERMISSION_GRANTED
    }

    if (required.isNotEmpty()) {
      ActivityCompat.requestPermissions(
        this,
        required.toTypedArray(),
        NETWORK_PERMISSIONS_REQUEST,
      )
    }
  }

  companion object {
    private const val NETWORK_PERMISSIONS_REQUEST = 4102
  }
}
