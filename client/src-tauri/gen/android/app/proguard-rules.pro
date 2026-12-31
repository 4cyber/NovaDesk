# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# If your project uses WebView with JS, uncomment the following
# and specify the fully qualified class name to the JavaScript interface
# class:
#-keepclassmembers class fqcn.of.javascript.interface.for.webview {
#   public *;
#}

# Uncomment this to preserve the line number information for
# debugging stack traces.
#-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile
# ML Kit (QR scanner) builds its components by reflection from the class names in
# its manifest: without their no-arg constructors R8 leaves it empty and
# BarcodeScanning.getClient() crashes the app on "QR" (1.0.14, release only).
-keep class * implements com.google.firebase.components.ComponentRegistrar {
  public <init>();
}
-keep class com.google.mlkit.**.*Registrar {
  public <init>();
}
# Called by name from the page (androidApp.ts)
-keepclassmembers class com.novadesk.app.MainActivity$ViewerBridge {
  @android.webkit.JavascriptInterface <methods>;
}
