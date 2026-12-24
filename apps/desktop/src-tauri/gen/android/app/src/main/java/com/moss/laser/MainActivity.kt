package com.moss.laser

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.View
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.annotation.Keep
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // 界面固定深色，状态栏与手势条用浅色图标
    val bars = SystemBarStyle.dark(Color.TRANSPARENT)
    enableEdgeToEdge(bars, bars)
    super.onCreate(savedInstanceState)
    // Android 15 起强制铺满全屏，WebView 又读不到系统栏边距：在这里统一让开状态栏、手势条、刘海与软键盘，
    // 否则状态栏会压住急停，键盘会挡住输入框
    val content = findViewById<View>(android.R.id.content)
    content.setBackgroundColor(Color.rgb(9, 9, 11))
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val safe = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or
          WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
      WindowInsetsCompat.CONSUMED
    }
  }
}

@Keep
object ApkInstaller {
  @Keep
  @JvmStatic
  fun installApk(context: Context, apkPath: String): String {
    return try {
      val apkFile = File(apkPath).canonicalFile
      val cacheRoot = File(context.cacheDir, "updates").canonicalFile
      if (!apkFile.isFile || !apkFile.path.startsWith(cacheRoot.path + File.separator)) {
        return "更新安装包路径无效"
      }
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
        !context.packageManager.canRequestPackageInstalls()
      ) {
        val permIntent = Intent(
          Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
          Uri.parse("package:${context.packageName}")
        ).apply {
          addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(permIntent)
        return "PERMISSION_REQUIRED:请在弹出的系统设置中允许 MOSS 安装应用更新，返回 MOSS 后再点一次按钮即可直接安装（无需重新下载）"
      }
      val uri = FileProvider.getUriForFile(
        context,
        "${context.packageName}.fileprovider",
        apkFile
      )
      val installIntent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(uri, "application/vnd.android.package-archive")
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      context.startActivity(installIntent)
      ""
    } catch (e: Throwable) {
      "无法打开系统安装界面：${e.message ?: e.javaClass.simpleName}"
    }
  }
}
