package com.moss.laser

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.View
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.annotation.Keep
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File

class MainActivity : TauriActivity() {
  // 默认实现按网页历史后退，退无可退就结束 App，会中断本机正在下发的任务；改由下面的回调处理
  override val handleBackNavigation: Boolean = false

  override fun onWebViewCreate(webView: WebView) {
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        // 前端先关弹窗或回上一页；没处理（已在首页，或连着没有这个函数的旧版电脑）就退到后台，进程和任务继续
        webView.evaluateJavascript(BACK_SCRIPT) { handled ->
          if (handled != "true") moveTaskToBack(true)
        }
      }
    })
  }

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

private const val BACK_SCRIPT =
  "typeof window.__mossHandleBack === 'function' && window.__mossHandleBack() === true"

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
