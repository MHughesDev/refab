// RefabSystemBars: where Android's status bar, navigation bar and a camera
// cutout are, and where the app's own view is, so the app keeps its controls
// out from under them (app-ui.md, "Look": the app fits inside the system
// bars). It only reads: nothing here changes the window. The JS side is
// modules/refab-system-bars/index.ts; the arithmetic is src/ui/system-bars.ts.

package app.refab.systembars

import android.os.Build
import android.view.View
import android.view.WindowInsets
import expo.modules.kotlin.functions.Queues
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

class RefabSystemBarsModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("RefabSystemBars")

    // In window pixels: the bars' insets (left, top, right, bottom), the
    // app's content view (x, y, width, height), the window's size, and the
    // density; null before the window is laid out.
    AsyncFunction("read") {
      read()
    }.runOnQueue(Queues.MAIN)
  }

  private fun read(): Map<String, Any>? {
    val activity = appContext.currentActivity ?: return null
    val decor = activity.window?.decorView ?: return null
    val content = activity.findViewById<View>(android.R.id.content) ?: return null
    val insets = decor.rootWindowInsets ?: return null
    if (decor.width == 0 || decor.height == 0) return null
    val bars = bars(insets)
    val at = IntArray(2)
    content.getLocationInWindow(at)
    return mapOf(
      "bars" to bars.toList(),
      "content" to listOf(at[0], at[1], content.width, content.height),
      "window" to listOf(decor.width, decor.height),
      "density" to activity.resources.displayMetrics.density.toDouble(),
    )
  }

  /** The system bars' and a cutout's insets: left, top, right, bottom. */
  private fun bars(insets: WindowInsets): IntArray =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      val i = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
      intArrayOf(i.left, i.top, i.right, i.bottom)
    } else {
      @Suppress("DEPRECATION")
      intArrayOf(insets.systemWindowInsetLeft, insets.systemWindowInsetTop, insets.systemWindowInsetRight, insets.systemWindowInsetBottom)
    }
}
