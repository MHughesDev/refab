package app.refab.qrscan

import java.awt.image.BufferedImage
import javax.imageio.ImageIO
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class QrDecoderTest {
  private fun resource(name: String) =
    requireNotNull(javaClass.classLoader.getResource(name)) { "missing test resource $name" }

  private fun pixels(image: BufferedImage): IntArray =
    image.getRGB(0, 0, image.width, image.height, null, 0, image.width)

  /**
   * pairing-qr.png is the tray's pairing code as a camera sees it: the modules
   * from the tray's own encoder (the qrcode crate, as
   * apps/bridge/src-tauri/src/qr.rs calls it), drawn tilted, in slight
   * perspective, blurred, noisy and unevenly lit (../../../jvm-test/make-fixture.py).
   */
  @Test
  fun pairing_scan_decodes_a_refab_qr() {
    val image = ImageIO.read(resource("pairing-qr.png"))
    val expected = resource("pairing-qr.txt").readText().trim()
    assertEquals(expected, QrDecoder.decode(image.width, image.height, pixels(image)))
  }

  @Test
  fun a_code_shown_light_on_dark_decodes_too() {
    val image = ImageIO.read(resource("pairing-qr.png"))
    val inverted = pixels(image).map { 0xFFFFFF xor it }.toIntArray()
    val expected = resource("pairing-qr.txt").readText().trim()
    assertEquals(expected, QrDecoder.decode(image.width, image.height, inverted))
  }

  @Test
  fun an_image_without_a_code_gives_null() {
    val width = 320
    val height = 240
    val gradient = IntArray(width * height) { i ->
      val v = (i % width) * 255 / width
      (0xFF shl 24) or (v shl 16) or (v shl 8) or v
    }
    assertNull(QrDecoder.decode(width, height, gradient))
  }
}
