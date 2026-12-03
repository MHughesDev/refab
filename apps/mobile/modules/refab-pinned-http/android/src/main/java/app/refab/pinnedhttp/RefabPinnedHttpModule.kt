// RefabPinnedHttp: every call from the app to the paired PC (REST, file
// upload, binary download, the app socket) goes through here, over a client that trusts only
// the pinned certificate (PinnedTls.kt). The JS side is
// modules/refab-pinned-http/index.ts and src/api/native-transport.ts.
//
// Nothing here logs. Errors carry a code and a fixed message, never a URL,
// header or body: the Authorization header holds the phone's credential.

package app.refab.pinnedhttp

import android.net.Uri
import android.util.Base64
import expo.modules.kotlin.Promise
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.exception.Exceptions
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import okhttp3.Call
import okhttp3.Callback
import okhttp3.Headers.Companion.toHeaders
import okhttp3.MediaType
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.BufferedSink
import okio.source

private fun coded(code: String) = CodedException(code, "The connection to the PC failed ($code).", null)

class RefabPinnedHttpModule : Module() {
  private val base: OkHttpClient by lazy { PinnedTls.baseClient() }
  private val sockets = ConcurrentHashMap<String, WebSocket>()

  private fun clientFor(fingerprint: String): OkHttpClient =
    try {
      PinnedTls.client(base, fingerprint)
    } catch (e: IllegalArgumentException) {
      throw coded(PinnedErrors.NOT_PINNED)
    }

  private fun enqueue(client: OkHttpClient, request: Request, promise: Promise) {
    client.newCall(request).enqueue(object : Callback {
      override fun onFailure(call: Call, e: IOException) {
        promise.reject(coded(PinnedErrors.codeOf(e)))
      }

      override fun onResponse(call: Call, response: Response) {
        try {
          response.use { promise.resolve(mapOf("status" to it.code, "body" to (it.body?.string() ?: ""))) }
        } catch (e: IOException) {
          promise.reject(coded(PinnedErrors.codeOf(e)))
        }
      }
    })
  }

  private fun event(socketId: String, type: String, extra: Map<String, Any?> = emptyMap()) {
    sendEvent("onSocketEvent", mapOf("socketId" to socketId, "type" to type) + extra)
  }

  override fun definition() = ModuleDefinition {
    Name("RefabPinnedHttp")
    Events("onSocketEvent")

    AsyncFunction("request") { method: String, url: String, headers: Map<String, String>, body: String?, fingerprint: String, promise: Promise ->
      val client = clientFor(fingerprint)
      val request = try {
        PinnedTls.request(method, url, headers, body)
      } catch (e: IllegalArgumentException) {
        throw coded(PinnedErrors.FAILED)
      }
      enqueue(client, request, promise)
    }

    // Streams a file the user picked (a content:// URI) to the PC.
    AsyncFunction("upload") { url: String, headers: Map<String, String>, fileUri: String, contentType: String, fingerprint: String, promise: Promise ->
      val client = clientFor(fingerprint)
      val resolver = (appContext.reactContext ?: throw Exceptions.ReactContextLost()).contentResolver
      val uri = Uri.parse(fileUri)
      val body = object : RequestBody() {
        override fun contentType(): MediaType? = contentType.toMediaTypeOrNull()
        override fun writeTo(sink: BufferedSink) {
          val input = resolver.openInputStream(uri) ?: throw IOException("file not readable")
          input.source().use { sink.writeAll(it) }
        }
      }
      val request = try {
        Request.Builder().url(PinnedTls.secureUrl(url)).headers(headers.toHeaders()).post(body).build()
      } catch (e: IllegalArgumentException) {
        throw coded(PinnedErrors.FAILED)
      }
      enqueue(client, request, promise)
    }

    // A binary GET (the 3D preview, a render, the scale card's PDF), at most
    // maxBytes, answered as base64. A non-2xx answer carries its (JSON) body
    // as text instead, for the error code.
    AsyncFunction("download") { url: String, headers: Map<String, String>, fingerprint: String, maxBytes: Double, promise: Promise ->
      val client = clientFor(fingerprint)
      val request = try {
        PinnedTls.request("GET", url, headers, null)
      } catch (e: IllegalArgumentException) {
        throw coded(PinnedErrors.FAILED)
      }
      client.newCall(request).enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) {
          promise.reject(coded(PinnedErrors.codeOf(e)))
        }

        override fun onResponse(call: Call, response: Response) {
          try {
            response.use {
              val body = it.body
              if (it.code !in 200..299) {
                promise.resolve(mapOf("status" to it.code, "body" to (body?.string() ?: ""), "base64" to null, "contentType" to null))
              } else {
                val bytes = body?.byteStream()?.use { input -> PinnedTls.readLimited(input, maxBytes.toLong()) } ?: ByteArray(0)
                promise.resolve(
                  mapOf(
                    "status" to it.code,
                    "body" to "",
                    "base64" to Base64.encodeToString(bytes, Base64.NO_WRAP),
                    "contentType" to body?.contentType()?.toString(),
                  ),
                )
              }
            }
          } catch (e: IOException) {
            promise.reject(coded(PinnedErrors.codeOf(e)))
          } catch (e: IllegalArgumentException) {
            promise.reject(coded(PinnedErrors.FAILED))
          }
        }
      })
    }

    // The same binary GET, streamed into a file in the app's own cache folder
    // (`exports/`, emptied first: only the latest download is kept) instead of
    // memory: a project's `.refab` export, up to maxBytes, for the share sheet.
    // A body over the limit or a broken read leaves no file. Answers the
    // file's `file://` URI and size; a non-2xx answer carries its body as text.
    AsyncFunction("downloadToFile") { url: String, headers: Map<String, String>, fingerprint: String, maxBytes: Double, fileName: String, promise: Promise ->
      val client = clientFor(fingerprint)
      val request = try {
        PinnedTls.request("GET", url, headers, null)
      } catch (e: IllegalArgumentException) {
        throw coded(PinnedErrors.FAILED)
      }
      val cache = (appContext.reactContext ?: throw Exceptions.ReactContextLost()).cacheDir
      val folder = java.io.File(cache, "exports")
      client.newCall(request).enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) {
          promise.reject(coded(PinnedErrors.codeOf(e)))
        }

        override fun onResponse(call: Call, response: Response) {
          val target = java.io.File(folder, PinnedTls.safeFileName(fileName))
          val partial = java.io.File(folder, "${target.name}.part")
          try {
            response.use {
              val body = it.body
              if (it.code !in 200..299) {
                promise.resolve(mapOf("status" to it.code, "body" to (body?.string() ?: ""), "uri" to null, "bytes" to 0))
                return
              }
              folder.mkdirs()
              folder.listFiles()?.forEach { old -> old.delete() }
              val written = partial.outputStream().use { out ->
                body?.byteStream()?.use { input -> PinnedTls.copyLimited(input, out, maxBytes.toLong()) } ?: 0L
              }
              if (!partial.renameTo(target)) throw IOException("could not keep the file")
              promise.resolve(mapOf("status" to it.code, "body" to "", "uri" to android.net.Uri.fromFile(target).toString(), "bytes" to written.toDouble()))
            }
          } catch (e: IOException) {
            partial.delete()
            promise.reject(coded(PinnedErrors.codeOf(e)))
          } catch (e: IllegalArgumentException) {
            partial.delete()
            promise.reject(coded(PinnedErrors.FAILED))
          }
        }
      })
    }

    Function("openSocket") { socketId: String, url: String, headers: Map<String, String>, fingerprint: String ->
      val client = clientFor(fingerprint)
      val request = try {
        Request.Builder().url(PinnedTls.secureUrl(url, socket = true)).headers(headers.toHeaders()).build()
      } catch (e: IllegalArgumentException) {
        throw coded(PinnedErrors.FAILED)
      }
      val socket = client.newWebSocket(request, object : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) = event(socketId, "open")
        override fun onMessage(webSocket: WebSocket, text: String) = event(socketId, "message", mapOf("text" to text))
        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
          webSocket.close(1000, null)
        }
        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
          sockets.remove(socketId)
          event(socketId, "closed", mapOf("code" to code))
        }
        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
          sockets.remove(socketId)
          // A refused upgrade (e.g. 401, or no Assistant on the PC) arrives with its HTTP status.
          event(socketId, "failed", mapOf("error" to PinnedErrors.codeOf(t), "code" to (response?.code ?: 1006)))
        }
      })
      sockets[socketId] = socket
    }

    Function("sendSocket") { socketId: String, text: String ->
      sockets[socketId]?.send(text) ?: false
    }

    Function("closeSocket") { socketId: String ->
      sockets.remove(socketId)?.close(1000, null)
    }

    OnDestroy {
      sockets.values.forEach { it.cancel() }
      sockets.clear()
    }
  }
}
