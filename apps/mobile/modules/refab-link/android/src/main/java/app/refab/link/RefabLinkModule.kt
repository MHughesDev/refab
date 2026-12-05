// RefabLink: the remote link (remote-link.md, "The phone"; ADR-0055,
// ADR-0056). Wraps RefabLinkNative (JNI into librefab_link_mobile.so), and
// while the link runs, watches the default network
// (ConnectivityManager.NetworkCallback) to tell the library and the app
// when it changes. The link runs only while the app is in the foreground:
// going to the background stops it. The JS side is ../../../../../../index.ts.
//
// Nothing here logs. Keys and S arrive as hex from secure storage, become
// byte arrays for the call only, and are wiped after it. Errors carry a code
// and a fixed message.
//
// Each start gives a per-start token that every connection to the link's
// loopback port must send first, so other apps cannot use the port. It goes
// to the pinned HTTP module's LinkToken (which writes it on each connection
// to that port), never to JS, and is cleared when the link stops.

package app.refab.link

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import expo.modules.kotlin.Promise
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

private fun coded(code: String) = CodedException(code, "The remote link failed ($code).", null)

private const val STOPPED = """{"state":"stopped"}"""

/**
 * app.refab.pinnedhttp.LinkToken (modules/refab-pinned-http), reached by
 * name: both modules load in the app's class loader, and this keeps the two
 * Gradle projects independent. Null when the pinned HTTP module is missing,
 * in which case the link does not start.
 */
private object PinnedLinkToken {
  private val holder: Class<*>? =
    try {
      Class.forName("app.refab.pinnedhttp.LinkToken")
    } catch (e: ClassNotFoundException) {
      null
    }

  /** True once the pinned HTTP module holds the token. */
  fun set(port: Int, token: ByteArray): Boolean {
    val cls = holder ?: return false
    return try {
      cls.getMethod("set", Int::class.javaPrimitiveType, ByteArray::class.java).invoke(null, port, token)
      true
    } catch (e: ReflectiveOperationException) {
      false
    } catch (e: IllegalArgumentException) {
      false
    }
  }

  fun clear() {
    try {
      holder?.getMethod("clear")?.invoke(null)
    } catch (e: ReflectiveOperationException) {
      // Nothing was set.
    }
  }
}

class RefabLinkModule : Module() {
  private var callback: ConnectivityManager.NetworkCallback? = null

  private fun connectivity(): ConnectivityManager? =
    appContext.reactContext?.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager

  /** Calls networkChanged() when the default network becomes another one, or its addresses change. */
  @Synchronized
  private fun watchNetwork() {
    if (callback != null) return
    val manager = connectivity() ?: return
    val cb = object : ConnectivityManager.NetworkCallback() {
      private var current: Network? = null
      private var addresses: List<String>? = null

      private fun changed() {
        if (RefabLinkNative.loaded) RefabLinkNative.networkChanged()
        sendEvent("onNetworkChanged", emptyMap<String, Any>())
      }

      override fun onAvailable(network: Network) {
        val before = current
        current = network
        // The first call reports the network the link started on.
        if (before != null && before != network) {
          addresses = null
          changed()
        }
      }

      override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
        if (network != current) return
        val now = linkProperties.linkAddresses.map { it.toString() }.sorted()
        val before = addresses
        addresses = now
        if (before != null && before != now) changed()
      }
    }
    try {
      manager.registerDefaultNetworkCallback(cb)
      callback = cb
    } catch (e: RuntimeException) {
      // Without the callback the link still works; it just does not migrate.
    }
  }

  @Synchronized
  private fun unwatchNetwork() {
    val cb = callback ?: return
    callback = null
    try {
      connectivity()?.unregisterNetworkCallback(cb)
    } catch (e: RuntimeException) {
      // Already gone.
    }
  }

  private fun stopLink() {
    unwatchNetwork()
    if (RefabLinkNative.loaded) RefabLinkNative.stop()
    PinnedLinkToken.clear()
  }

  override fun definition() = ModuleDefinition {
    Name("RefabLink")
    Events("onNetworkChanged")

    AsyncFunction("generateKey") { promise: Promise ->
      if (!RefabLinkNative.loaded) throw coded("ERR_LINK_UNAVAILABLE")
      val seed = RefabLinkNative.generateKey() ?: throw coded("ERR_LINK_KEY")
      try {
        val public = RefabLinkNative.publicKey(seed) ?: throw coded("ERR_LINK_KEY")
        promise.resolve(mapOf("seed" to LinkHex.encode(seed), "publicKey" to LinkHex.encode(public)))
      } finally {
        seed.fill(0)
      }
    }

    // Starting binds sockets and the DHT client (which resolves its bootstrap
    // nodes), so it runs on a thread of its own.
    AsyncFunction("start") { pcLinkKey: String, phoneSeed: String, linkSecret: String, stunServers: List<String>, promise: Promise ->
      if (!RefabLinkNative.loaded) throw coded("ERR_LINK_UNAVAILABLE")
      val pc = LinkHex.decode32(pcLinkKey)
      val seed = LinkHex.decode32(phoneSeed)
      val secret = LinkHex.decode32(linkSecret)
      if (pc == null || seed == null || secret == null) {
        seed?.fill(0)
        secret?.fill(0)
        throw coded("ERR_LINK_KEYS")
      }
      val stun = stunServers.joinToString("\n")
      Thread {
        val started = try {
          RefabLinkNative.start(pc, seed, secret, stun)
        } catch (e: UnsatisfiedLinkError) {
          null
        } finally {
          seed.fill(0)
          secret.fill(0)
        }
        var port = -1
        if (started != null && started.size == 34) {
          val token = started.copyOfRange(2, 34)
          val p = ((started[0].toInt() and 0xff) shl 8) or (started[1].toInt() and 0xff)
          if (p > 0 && PinnedLinkToken.set(p, token)) port = p
          token.fill(0)
        }
        started?.fill(0)
        if (port > 0) {
          watchNetwork()
          promise.resolve(port)
        } else {
          stopLink()
          promise.reject(coded("ERR_LINK_START"))
        }
      }.start()
    }

    // Blocks until connected or unreachable, so on a thread of its own.
    AsyncFunction("awaitSettled") { timeoutMs: Int, promise: Promise ->
      if (!RefabLinkNative.loaded) {
        promise.resolve(STOPPED)
        return@AsyncFunction
      }
      Thread {
        val status = try {
          RefabLinkNative.awaitSettled(timeoutMs)
        } catch (e: UnsatisfiedLinkError) {
          STOPPED
        }
        promise.resolve(status)
      }.start()
    }

    Function("status") {
      if (RefabLinkNative.loaded) RefabLinkNative.status() else STOPPED
    }

    Function("stop") {
      stopLink()
    }

    Function("networkChanged") {
      if (RefabLinkNative.loaded) RefabLinkNative.networkChanged()
    }

    // The link runs only while the app is in the foreground (remote-link.md).
    // The app starts it again when it next needs it.
    OnActivityEntersBackground {
      stopLink()
    }

    OnDestroy {
      stopLink()
    }
  }
}
