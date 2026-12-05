// RefabQrScan: reads the pairing QR code from a camera still with ZXing core
// (QrDecoder.kt), on the phone, with no Google Play services, ML Kit or
// network (ADR-0051). The JS side is modules/refab-qr-scan/index.ts and
// src/pairing/scan.ts.
//
// The still is deleted as soon as it is read, code or not, and only a file in
// the app's own cache folder (where expo-camera saves it) is read or deleted.
// Nothing here logs: a decoded text is a one-time pairing code.

package app.refab.qrscan

import android.graphics.BitmapFactory
import android.net.Uri
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.io.File

/** The long edge a still is read at: enough for the tray's code, small enough to be quick. */
private const val MAX_LONG_EDGE = 1600

private fun coded(code: String) = CodedException(code, "The camera picture could not be read ($code).", null)

class RefabQrScanModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("RefabQrScan")

    // The QR code's text in the still at `uri` (a file:// URI in the app's
    // cache folder), or null when it holds none. The file is deleted.
    AsyncFunction("decodeImageFile") { uri: String ->
      val file = stillFile(uri)
      try {
        decode(file)
      } finally {
        file.delete()
      }
    }
  }

  private fun stillFile(uri: String): File {
    // The folder expo-camera saves its pictures under (appContext.cacheDirectory/Camera).
    val cache = appContext.cacheDirectory.canonicalFile
    val parsed = Uri.parse(uri)
    if (parsed.scheme != "file") throw coded("ERR_NOT_A_FILE")
    val file = File(parsed.path ?: throw coded("ERR_NOT_A_FILE")).canonicalFile
    if (!file.path.startsWith(cache.path + File.separator)) throw coded("ERR_NOT_IN_CACHE")
    return file
  }

  private fun decode(file: File): String? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(file.path, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sample = 1
    while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= MAX_LONG_EDGE) sample *= 2
    val bitmap = BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
    try {
      val pixels = IntArray(bitmap.width * bitmap.height)
      bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
      return QrDecoder.decode(bitmap.width, bitmap.height, pixels)
    } finally {
      bitmap.recycle()
    }
  }
}
