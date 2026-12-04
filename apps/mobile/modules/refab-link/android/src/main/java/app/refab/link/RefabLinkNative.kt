// The JNI functions of librefab_link_mobile.so (apps/mobile/native/refab-link,
// src/android.rs; ADR-0056). The signatures here and there must match: a
// mismatch is an UnsatisfiedLinkError at the first call, which
// RefabLinkModule turns into "the link could not start".

package app.refab.link

object RefabLinkNative {
  /** False when the library is missing (an ABI it was not built for). */
  val loaded: Boolean =
    try {
      System.loadLibrary("refab_link_mobile")
      true
    } catch (e: UnsatisfiedLinkError) {
      false
    }

  /**
   * 34 bytes: the loopback port (2, big-endian), then this start's link token
   * (32), which every connection to the port must send first; null when the
   * link could not start. The arrays are 32 bytes each; the caller wipes them
   * after, and wipes the result once it has handed the token on.
   */
  @JvmStatic external fun start(pcLinkKey: ByteArray, phoneSeed: ByteArray, linkSecret: ByteArray, stunServers: String): ByteArray?

  @JvmStatic external fun stop()

  @JvmStatic external fun status(): String

  @JvmStatic external fun awaitSettled(timeoutMs: Int): String

  @JvmStatic external fun networkChanged()

  /** A new link key's 32-byte seed. */
  @JvmStatic external fun generateKey(): ByteArray?

  /** The 32-byte public key of a seed. */
  @JvmStatic external fun publicKey(seed: ByteArray): ByteArray?

  @JvmStatic external fun isRunning(): Boolean
}

/** Lower-case hex, and back (exactly 32 bytes, or null). */
object LinkHex {
  private const val DIGITS = "0123456789abcdef"

  fun encode(bytes: ByteArray): String {
    val out = StringBuilder(bytes.size * 2)
    for (b in bytes) {
      val v = b.toInt() and 0xff
      out.append(DIGITS[v ushr 4]).append(DIGITS[v and 0x0f])
    }
    return out.toString()
  }

  fun decode32(hex: String): ByteArray? {
    if (hex.length != 64) return null
    val out = ByteArray(32)
    for (i in 0 until 32) {
      val hi = DIGITS.indexOf(hex[2 * i])
      val lo = DIGITS.indexOf(hex[2 * i + 1])
      if (hi < 0 || lo < 0) {
        out.fill(0)
        return null
      }
      out[i] = ((hi shl 4) or lo).toByte()
    }
    return out
  }
}
