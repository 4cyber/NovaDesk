package com.novadesk.app

import android.content.Context
import android.content.res.Configuration
import android.net.wifi.WifiManager
import android.os.Bundle
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  /** Wi-Fi drops multicast packets unless an app holds this lock: without it the
   *  mDNS answers of the PCs never reach discovery.rs ("Nella tua rete"). Held only
   *  while the app is in the foreground, as it costs some battery. */
  private var multicastLock: WifiManager.MulticastLock? = null

  override fun onResume() {
    super.onResume()
    if (multicastLock == null) {
      val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
      multicastLock = wifi?.createMulticastLock("novadesk-mdns")?.apply {
        setReferenceCounted(false)
      }
    }
    multicastLock?.acquire()
  }

  override fun onPause() {
    multicastLock?.release()
    super.onPause()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Edge-to-edge draws the webview under the status and navigation bars, and
    // most Android WebViews report env(safe-area-inset-*) as 0: the page cannot
    // avoid the bars and touches near the edges land on them. Keep the webview
    // inside the bars (and above the keyboard) and paint the theme colour behind them.
    val content = findViewById<View>(android.R.id.content)
    val night = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
      Configuration.UI_MODE_NIGHT_YES
    content.setBackgroundColor(if (night) 0xFF0E1014.toInt() else 0xFFF4F5F8.toInt())
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
      view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
      WindowInsetsCompat.CONSUMED
    }
  }
}
