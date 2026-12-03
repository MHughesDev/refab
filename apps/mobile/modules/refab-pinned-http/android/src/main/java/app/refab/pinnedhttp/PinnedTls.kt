// The pinned TLS client behind RefabPinnedHttpModule. Plain JVM + OkHttp, no
// Android, so it is unit-tested on the JVM (../../../../../test, run by
// modules/refab-pinned-http/jvm-test).
//
// The PC's server presents a self-signed certificate; the phone learned the
// SHA-256 of its DER bytes from the pairing QR code (safety-policy.md "Phone
// pairing and agent credentials", ADR-0028). The only certificate trusted is
// the one with exactly that fingerprint. No system trust store, no chain
// building, and no host-name check: the pin is the server's identity, and the
// PC is reached by its private-network address, which no certificate names.

package app.refab.pinnedhttp

import java.io.IOException
import java.io.InputStream
import java.io.InterruptedIOException
import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager
import okhttp3.ConnectionSpec
import okhttp3.Headers.Companion.toHeaders
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody

/** A response body longer than the caller allowed. */
class TooLargeException : IOException("the response is too large")

/** The server's certificate is not the pinned one. */
class CertificateMismatchException(message: String) : CertificateException(message)

/** Error codes the JS side maps (src/api/native-transport.ts). */
object PinnedErrors {
  const val CERT_MISMATCH = "ERR_CERT_MISMATCH"
  const val UNREACHABLE = "ERR_UNREACHABLE"
  const val TIMEOUT = "ERR_TIMEOUT"
  const val FAILED = "ERR_FAILED"
  const val NOT_PINNED = "ERR_NOT_PINNED"
  const val TOO_LARGE = "ERR_TOO_LARGE"

  /** The code for a failed call. Looks only at exception types, never at messages, URLs or headers. */
  fun codeOf(error: Throwable): String {
    var e: Throwable? = error
    val seen = HashSet<Throwable>()
    while (e != null && seen.add(e)) {
      if (e is CertificateMismatchException) return CERT_MISMATCH
      if (e is TooLargeException) return TOO_LARGE
      e = e.cause
    }
    return when (error) {
      is SocketTimeoutException -> TIMEOUT
      is UnknownHostException, is ConnectException, is NoRouteToHostException -> UNREACHABLE
      is InterruptedIOException -> TIMEOUT
      else -> FAILED
    }
  }
}

/** Trusts exactly one server certificate: the one whose DER bytes hash (SHA-256) to [fingerprint]. */
class PinnedTrustManager(fingerprint: String) : X509TrustManager {
  private val pin: ByteArray

  init {
    require(PinnedTls.FINGERPRINT.matches(fingerprint)) { "not a SHA-256 fingerprint" }
    pin = fingerprint.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
  }

  override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
    val leaf = chain?.firstOrNull() ?: throw CertificateMismatchException("no server certificate")
    val actual = MessageDigest.getInstance("SHA-256").digest(leaf.encoded)
    if (!MessageDigest.isEqual(actual, pin)) {
      throw CertificateMismatchException("the server's certificate is not the paired PC's")
    }
  }

  override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
    throw CertificateException("client certificates are not accepted")
  }

  override fun getAcceptedIssuers(): Array<X509Certificate> = arrayOf()
}

object PinnedTls {
  val FINGERPRINT = Regex("^[0-9a-f]{64}$")

  /** The SHA-256 of a certificate's DER bytes, lower-case hex: the form the QR code carries. */
  fun fingerprintOf(certificate: X509Certificate): String =
    MessageDigest.getInstance("SHA-256").digest(certificate.encoded).joinToString("") { "%02x".format(it) }

  /** No redirects, no cookies, no cache, TLS only. Shares [base]'s connection pool and threads. */
  fun baseClient(): OkHttpClient =
    OkHttpClient.Builder()
      .connectTimeout(10, TimeUnit.SECONDS)
      .readTimeout(30, TimeUnit.SECONDS)
      .writeTimeout(60, TimeUnit.SECONDS)
      .pingInterval(25, TimeUnit.SECONDS)
      .followRedirects(false)
      .followSslRedirects(false)
      .retryOnConnectionFailure(false)
      .connectionSpecs(listOf(ConnectionSpec.MODERN_TLS))
      .cache(null)
      .build()

  private val clients = ConcurrentHashMap<String, OkHttpClient>()

  /** A client that trusts only the certificate with [fingerprint]. */
  fun client(base: OkHttpClient, fingerprint: String): OkHttpClient {
    if (!FINGERPRINT.matches(fingerprint)) throw IllegalArgumentException("not pinned")
    return clients.getOrPut(fingerprint) {
      val trust = PinnedTrustManager(fingerprint)
      val tls = SSLContext.getInstance("TLS")
      tls.init(null, arrayOf(trust), null)
      base.newBuilder()
        .sslSocketFactory(tls.socketFactory, trust)
        // The pin is the identity; the PC's LAN address is in no certificate.
        .hostnameVerifier(HostnameVerifier { _, _ -> true })
        .build()
    }
  }

  /** Parses an https:// (or, for sockets, wss://) URL; anything else is refused. */
  fun secureUrl(url: String, socket: Boolean = false): HttpUrl {
    val scheme = if (socket) "wss://" else "https://"
    if (!url.startsWith(scheme)) throw IllegalArgumentException("only $scheme")
    // OkHttp reads wss:// as https:// for the handshake.
    val parsed = ("https://" + url.removePrefix(scheme)).toHttpUrlOrNull()
    return parsed ?: throw IllegalArgumentException("bad URL")
  }

  fun request(method: String, url: String, headers: Map<String, String>, body: String?): Request {
    val requestBody: RequestBody? = when {
      body != null -> body.toRequestBody((headers.entries.firstOrNull { it.key.equals("Content-Type", true) }?.value ?: "application/json").toMediaTypeOrNull())
      method == "POST" || method == "PUT" || method == "PATCH" -> ByteArray(0).toRequestBody(null)
      else -> null
    }
    return Request.Builder().url(secureUrl(url)).headers(headers.toHeaders()).method(method, requestBody).build()
  }

  /**
   * Reads a binary body (a 3D preview, a render, the scale card's PDF) of at
   * most [maxBytes]; a longer one stops the read with [TooLargeException], so
   * the PC cannot make the phone hold more than the caller allowed.
   */
  fun readLimited(input: InputStream, maxBytes: Long): ByteArray {
    require(maxBytes in 0..Int.MAX_VALUE.toLong() - 1) { "bad limit" }
    val out = java.io.ByteArrayOutputStream()
    val buffer = ByteArray(64 * 1024)
    var total = 0L
    while (true) {
      val n = input.read(buffer)
      if (n < 0) break
      total += n
      if (total > maxBytes) throw TooLargeException()
      out.write(buffer, 0, n)
    }
    return out.toByteArray()
  }

  /**
   * Streams a binary body (a project's `.refab` export) to [output], at most
   * [maxBytes]; a longer one stops with [TooLargeException], so the PC cannot
   * fill the phone with more than the caller allowed. Returns the bytes written.
   */
  fun copyLimited(input: InputStream, output: java.io.OutputStream, maxBytes: Long): Long {
    require(maxBytes >= 0) { "bad limit" }
    val buffer = ByteArray(64 * 1024)
    var total = 0L
    while (true) {
      val n = input.read(buffer)
      if (n < 0) break
      total += n
      if (total > maxBytes) throw TooLargeException()
      output.write(buffer, 0, n)
    }
    return total
  }

  /**
   * The name of a downloaded file in the app's own cache folder: letters,
   * digits, `-`, `_`, `.` and spaces only (anything else becomes `_`), at most
   * 100 characters, never empty, never starting with a dot, so it cannot name
   * a folder or reach outside the one it is written to.
   */
  fun safeFileName(name: String): String {
    val cleaned = name.map { if (it.isLetterOrDigit() && it.code < 128 || it in "-_. ") it else '_' }.joinToString("").trim().take(100)
    val noDot = cleaned.trimStart('.')
    return if (noDot.isEmpty() || noDot.all { it == '.' || it == ' ' }) "download" else noDot
  }
}
