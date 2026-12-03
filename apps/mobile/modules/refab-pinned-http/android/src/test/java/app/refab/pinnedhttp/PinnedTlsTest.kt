// The pinned client against a real TLS server (MockWebServer) with a
// self-signed certificate, like the PC's.

package app.refab.pinnedhttp

import java.io.IOException
import java.net.ServerSocket
import java.util.concurrent.TimeUnit
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.tls.HandshakeCertificates
import okhttp3.tls.HeldCertificate
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class PinnedTlsTest {
  private val pcCertificate = HeldCertificate.Builder().commonName("Refab PC").build()
  private val otherCertificate = HeldCertificate.Builder().commonName("Somebody else").build()
  private val server = MockWebServer()
  private val base: OkHttpClient = PinnedTls.baseClient().newBuilder().connectTimeout(2, TimeUnit.SECONDS).build()

  @Before
  fun start() {
    val serverTls = HandshakeCertificates.Builder().heldCertificate(pcCertificate).build()
    server.useHttps(serverTls.sslSocketFactory(), false)
    server.start()
  }

  @After
  fun stop() {
    server.shutdown()
  }

  // The QR code names the PC by its LAN address; no certificate names it.
  private fun url(path: String) = "https://127.0.0.1:${server.port}$path"

  @Test
  fun join_by_qr_pins_certificate() {
    server.enqueue(MockResponse().setBody("""{"ok":true}"""))
    val fingerprint = PinnedTls.fingerprintOf(pcCertificate.certificate)
    val client = PinnedTls.client(base, fingerprint)
    client.newCall(PinnedTls.request("GET", url("/v1/me"), mapOf("Authorization" to "Bearer x"), null)).execute().use {
      assertEquals(200, it.code)
      assertEquals("""{"ok":true}""", it.body?.string())
    }
    assertEquals("Bearer x", server.takeRequest().getHeader("Authorization"))
  }

  @Test
  fun pinned_certificate_mismatch_refuses() {
    server.enqueue(MockResponse().setBody("secret"))
    val client = PinnedTls.client(base, PinnedTls.fingerprintOf(otherCertificate.certificate))
    val error = assertThrows(IOException::class.java) {
      client.newCall(PinnedTls.request("GET", url("/v1/me"), mapOf("Authorization" to "Bearer x"), null)).execute()
    }
    assertEquals(PinnedErrors.CERT_MISMATCH, PinnedErrors.codeOf(error))
    assertEquals("no request reached the server", 0, server.requestCount)
  }

  @Test
  fun the_system_trust_store_is_not_consulted() {
    // A certificate the default client would refuse (self-signed) is accepted
    // only through the pin, and the default client gets nothing.
    server.enqueue(MockResponse().setBody("x"))
    assertThrows(IOException::class.java) {
      OkHttpClient().newCall(Request.Builder().url(url("/")).build()).execute()
    }
  }

  @Test
  fun only_https_and_wss_and_a_real_pin() {
    assertThrows(IllegalArgumentException::class.java) { PinnedTls.request("GET", "http://127.0.0.1:1/v1/me", emptyMap(), null) }
    assertThrows(IllegalArgumentException::class.java) { PinnedTls.secureUrl("ws://127.0.0.1:1/v1/app/socket", socket = true) }
    assertEquals("https", PinnedTls.secureUrl("wss://127.0.0.1:1/v1/app/socket", socket = true).scheme)
    for (bad in listOf("", "abc", "A".repeat(64), "0".repeat(63), "0".repeat(65))) {
      assertThrows(IllegalArgumentException::class.java) { PinnedTls.client(base, bad) }
    }
    assertTrue(base.connectionSpecs.none { !it.isTls })
    assertFalse(base.followRedirects)
  }

  @Test
  fun error_codes() {
    val closed = ServerSocket(0).use { it.localPort }
    val client = PinnedTls.client(base, PinnedTls.fingerprintOf(pcCertificate.certificate))
    val error = assertThrows(IOException::class.java) {
      client.newCall(PinnedTls.request("GET", "https://127.0.0.1:$closed/v1/me", emptyMap(), null)).execute()
    }
    assertEquals(PinnedErrors.UNREACHABLE, PinnedErrors.codeOf(error))
    assertEquals(PinnedErrors.TIMEOUT, PinnedErrors.codeOf(java.net.SocketTimeoutException()))
    assertEquals(PinnedErrors.FAILED, PinnedErrors.codeOf(IOException("https://pc/v1/secrets Bearer x")))
  }

  @Test
  fun binary_download_is_pinned_and_bounded() {
    val glb = ByteArray(300_000) { (it % 251).toByte() }
    server.enqueue(MockResponse().setBody(okio.Buffer().write(glb)))
    val client = PinnedTls.client(base, PinnedTls.fingerprintOf(pcCertificate.certificate))
    client.newCall(PinnedTls.request("GET", url("/v1/files/fil_1/content"), mapOf("Authorization" to "Bearer x"), null)).execute().use {
      assertTrue(glb.contentEquals(PinnedTls.readLimited(it.body!!.byteStream(), glb.size.toLong())))
    }
    server.enqueue(MockResponse().setBody(okio.Buffer().write(glb)))
    client.newCall(PinnedTls.request("GET", url("/v1/files/fil_1/content"), emptyMap(), null)).execute().use {
      val error = assertThrows(IOException::class.java) { PinnedTls.readLimited(it.body!!.byteStream(), glb.size - 1L) }
      assertEquals(PinnedErrors.TOO_LARGE, PinnedErrors.codeOf(error))
    }
    // Another certificate gets no download either.
    val other = PinnedTls.client(base, PinnedTls.fingerprintOf(otherCertificate.certificate))
    val error = assertThrows(IOException::class.java) {
      other.newCall(PinnedTls.request("GET", url("/v1/files/fil_1/content"), emptyMap(), null)).execute()
    }
    assertEquals(PinnedErrors.CERT_MISMATCH, PinnedErrors.codeOf(error))
  }

  @Test
  fun anExportStreamsToAFileUpToItsLimit() {
    val archive = ByteArray(300_000) { (it % 251).toByte() }
    server.enqueue(MockResponse().setBody(okio.Buffer().write(archive)))
    val client = PinnedTls.client(base, PinnedTls.fingerprintOf(pcCertificate.certificate))
    val file = java.io.File.createTempFile("export", ".refab")
    try {
      client.newCall(PinnedTls.request("GET", url("/v1/projects/prj_1/export"), mapOf("Authorization" to "Bearer x"), null)).execute().use {
        val written = file.outputStream().use { out -> PinnedTls.copyLimited(it.body!!.byteStream(), out, archive.size.toLong()) }
        assertEquals(archive.size.toLong(), written)
      }
      assertTrue(archive.contentEquals(file.readBytes()))
      // One byte over the limit stops the copy.
      server.enqueue(MockResponse().setBody(okio.Buffer().write(archive)))
      client.newCall(PinnedTls.request("GET", url("/v1/projects/prj_1/export"), emptyMap(), null)).execute().use {
        val error = assertThrows(IOException::class.java) {
          file.outputStream().use { out -> PinnedTls.copyLimited(it.body!!.byteStream(), out, archive.size - 1L) }
        }
        assertEquals(PinnedErrors.TOO_LARGE, PinnedErrors.codeOf(error))
      }
    } finally {
      file.delete()
    }
  }

  @Test
  fun aDownloadedFileNameStaysInItsFolder() {
    assertEquals("Amplifier knob.refab", PinnedTls.safeFileName("Amplifier knob.refab"))
    assertEquals("_.._etc_passwd", PinnedTls.safeFileName("/../etc/passwd"))
    assertEquals("download", PinnedTls.safeFileName(".."))
    assertEquals("download", PinnedTls.safeFileName(""))
    assertEquals("refab", PinnedTls.safeFileName(".refab"))
    assertEquals("Kn_b_.refab", PinnedTls.safeFileName("Knöb?.refab"))
    assertEquals(100, PinnedTls.safeFileName("a".repeat(300)).length)
  }
}
