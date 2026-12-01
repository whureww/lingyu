package com.sliy.islandlink

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.widget.Toast
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONObject
import java.util.concurrent.TimeUnit

object WsClient {

    private const val PREF = "island_link"

    private var ws: WebSocket? = null
    private var token: String? = null
    private var context: Context? = null
    private var batteryThread: Thread? = null

    @Volatile
    var statusText: ((String) -> Unit)? = null

    val connected: Boolean
        get() = ws != null

    fun connect(context: Context, host: String, port: Int, code: String, deviceName: String) {
        this.context = context.applicationContext
        val prefs = this.context!!.getSharedPreferences(PREF, Context.MODE_PRIVATE)
        token = prefs.getString("token", null)

        val client = OkHttpClient.Builder()
            .pingInterval(20, TimeUnit.SECONDS)
            .build()
        val request = Request.Builder().url("ws://$host:$port").build()

        statusText?.invoke("连接中...")
        ws = client.newWebSocket(request, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                val json = JSONObject()
                    .put("type", "pair")
                    .put("code", code)
                    .put("name", deviceName)
                token?.let { json.put("token", it) }
                webSocket.send(json.toString())
                statusText?.invoke("已连接，正在配对...")
                startBatteryLoop()
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                val obj = runCatching { JSONObject(text) }.getOrNull() ?: return
                when (obj.optString("type")) {
                    "paired" -> {
                        token = obj.optString("token")
                        prefs.edit().putString("token", token).apply()
                        statusText?.invoke("配对成功，通知转发已开启")
                    }
                    "pair_failed" -> statusText?.invoke("配对码不正确，请在电脑端刷新后重试")
                    // 电脑端 AI 起草的回复：复制到剪贴板并提示
                    "reply" -> {
                        val text = obj.optString("text")
                        if (text.isNotEmpty()) {
                            val ctx = context ?: return
                            val cb =
                                ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                            cb.setPrimaryClip(ClipData.newPlainText("island_reply", text))
                            Toast.makeText(ctx, "已复制 AI 回复，去聊天框粘贴发送吧", Toast.LENGTH_LONG)
                                .show()
                        }
                    }
                }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                ws = null
                stopBatteryLoop()
                statusText?.invoke("连接失败: ${t.message}")
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                ws = null
                stopBatteryLoop()
                statusText?.invoke("连接已断开")
            }
        })
    }

    /** 附加 token 后发送；未连接或未配对返回 false */
    fun send(json: JSONObject): Boolean {
        val socket = ws ?: return false
        val t = token ?: return false
        json.put("token", t)
        return socket.send(json.toString())
    }

    private fun startBatteryLoop() {
        stopBatteryLoop()
        batteryThread = Thread {
            val ctx = context ?: return@Thread
            val filter = IntentFilter(Intent.ACTION_BATTERY_CHANGED)
            while (!Thread.currentThread().isInterrupted && ws != null) {
                val intent = ctx.registerReceiver(null, filter)
                if (intent != null) {
                    val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
                    val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, -1)
                    val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
                    val charging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
                        status == BatteryManager.BATTERY_STATUS_FULL
                    if (level >= 0 && scale > 0) {
                        send(
                            JSONObject()
                                .put("type", "battery")
                                .put("level", level * 100 / scale)
                                .put("charging", charging)
                        )
                    }
                }
                try {
                    // 15 秒一跳：既是电量心跳，也用于尽快接收电脑端下发的回复
                    Thread.sleep(15_000)
                } catch (_: InterruptedException) {
                    break
                }
            }
        }.also { it.start() }
    }

    private fun stopBatteryLoop() {
        batteryThread?.interrupt()
        batteryThread = null
    }
}
