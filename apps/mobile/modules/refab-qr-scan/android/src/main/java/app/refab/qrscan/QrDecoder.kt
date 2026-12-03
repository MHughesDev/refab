// Reads a QR code from an image's pixels with ZXing core (Apache-2.0, pure
// Java, no network): the pairing code the tray shows, without Google Play
// services or ML Kit (ADR-0051). Plain JVM code, so ../jvm-test runs its test
// without the Android SDK; RefabQrScanModule.kt feeds it a camera still.

package app.refab.qrscan

import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.LuminanceSource
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.GlobalHistogramBinarizer
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader

object QrDecoder {
  private val HINTS: Map<DecodeHintType, Any> = mapOf(
    DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
    DecodeHintType.TRY_HARDER to true,
    DecodeHintType.CHARACTER_SET to "UTF-8",
  )

  /**
   * The text of the first QR code found in an image of `width` × `height`
   * pixels, given row by row as ARGB (as `Bitmap.getPixels` and
   * `BufferedImage.getRGB` give them), or null when there is none.
   */
  fun decode(width: Int, height: Int, argb: IntArray): String? {
    require(width > 0 && height > 0 && argb.size >= width * height) { "bad image size" }
    val source = RGBLuminanceSource(width, height, argb)
    return decode(source) ?: decode(source.invert())
  }

  private fun decode(source: LuminanceSource): String? {
    for (bitmap in listOf(BinaryBitmap(HybridBinarizer(source)), BinaryBitmap(GlobalHistogramBinarizer(source)))) {
      try {
        return QRCodeReader().decode(bitmap, HINTS).text
      } catch (_: ReaderException) {
        // No code with this binarizer: try the next.
      }
    }
    return null
  }
}
