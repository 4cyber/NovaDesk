package com.novadesk.app

import android.content.Context
import android.content.res.Configuration
import android.graphics.Color
import android.net.wifi.WifiManager
import android.os.Bundle
import android.view.View
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

class MainActivity : TauriActivity() {
  /** Wi-Fi drops multicast packets unless an app holds this lock: without it the
   *  mDNS answers of the PCs never reach discovery.rs ("Nella tua rete"). Held only
   *  while the list is on screen, as it costs some battery and slows the Wi-Fi down. */
  private var multicastLock: WifiManager.MulticastLock? = null
  private var resumed = false

  /** The remote screen is shown (androidApp.ts). */
  private var viewerMode = false

  override fun onResume() {
    super.onResume()
    resumed = true
    if (multicastLock == null) {
      val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
      multicastLock = wifi?.createMulticastLock("novadesk-mdns")?.apply {
        setReferenceCounted(false)
      }
    }
    updateMulticast()
  }

  override fun onPause() {
    resumed = false
    updateMulticast()
    super.onPause()
  }

  private fun updateMulticast() {
    if (resumed && !viewerMode) multicastLock?.acquire() else multicastLock?.release()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Edge-to-edge draws the webview under the status and navigation bars, and
    // most Android WebViews report env(safe-area-inset-*) as 0: the page cannot
    // avoid the bars and touches near the edges land on them. Keep the webview
    // inside the bars (and above the keyboard) and paint the theme colour behind them.
    paintBackground()
    ViewCompat.setOnApplyWindowInsetsListener(findViewById(android.R.id.content)) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
      view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
      WindowInsetsCompat.CONSUMED
    }
  }

  /** The theme can change while the app is open (`uiMode` in the manifest). */
  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    paintBackground()
  }

  private fun paintBackground() {
    val night = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
      Configuration.UI_MODE_NIGHT_YES
    findViewById<View>(android.R.id.content).setBackgroundColor(
      when {
        viewerMode -> Color.BLACK
        night -> 0xFF0E1014.toInt()
        else -> 0xFFF4F5F8.toInt()
      }
    )
  }

  /** Called before the page is loaded: the bridge is there from the start. */
  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webView.addJavascriptInterface(ViewerBridge(), "NovaDeskAndroid")
  }

  /** Kept by name in proguard-rules.pro. */
  inner class ViewerBridge {
    @JavascriptInterface
    fun setViewer(on: Boolean) {
      runOnUiThread { applyViewerMode(on) }
    }
  }

  private fun applyViewerMode(on: Boolean) {
    viewerMode = on
    val bars = WindowCompat.getInsetsController(window, window.decorView)
    if (on) {
      // Watching without touching must not let the phone go to sleep
      window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
      bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
      bars.hide(WindowInsetsCompat.Type.systemBars())
    } else {
      window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
      bars.show(WindowInsetsCompat.Type.systemBars())
    }
    updateMulticast()
    paintBackground()
  }
}
