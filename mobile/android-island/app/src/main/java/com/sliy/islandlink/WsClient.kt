package com.sliy.islandlink

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.SharedPreferences
import android.os.BatteryManager
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONObject
import java.util.concurrent.TimeUnit
import kotlin.math.min

object WsClient {

    private const val PREF = "island_link"

    private var ws: WebSocket? = null
    private var token: String? = null
    private var context: Context? = null
    private var batteryThread: Thread? = null
    private val mainHandler = Handler(Looper.getMainLooper())

    // 断线自动重连：切后台被系统杀连接后按指数退避重试
    private var lastParams: Array<Any>? = null
    private var reconnectAttempt = 0
    private var pairingDead = false // 配对失效（电脑重启过）后停止自动重连，等用户输入新配对码

    @Volatile
    var statusText: ((String) -> Unit)? = null

    val connected: Boolean
        get() = ws != null

    fun connect(context: Context, host: String, port: Int, code: String, deviceName: String) {
        this.context = context.applicationContext
        lastParams = arrayOf(this.context!!, host, port, code, deviceName)
        reconnectAttempt = 0
        pairingDead = false
        mainHandler.removeCallbacksAndMessages(null)
        doConnect(host, port, code, deviceName)
    }

    private fun prefs(): SharedPreferences? =
        context?.getSharedPreferences(PREF, Context.MODE_PRIVATE)

    private fun doConnect(host: String, port: Int, code: String, deviceName: String) {
        val ctx = context ?: return
        val client = OkHttpClient.Builder()
            .pingInterval(20, TimeUnit.SECONDS)
            .build()
        val request = Request.Builder().url("ws://$host:$port").build()

        statusText?.invoke("连接中...")
        ws = client.newWebSocket(request, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                // 有历史 token 直接带 token 配对（电脑端免码），否则走配对码
                val json = JSONObject().put("type", "pair").put("name", deviceName)
                if (code.isNotEmpty()) json.put("code", code)
                token?.let { json.put("token", it) }
                webSocket.send(json.toString())
                statusText?.invoke("已连接，正在配对...")
                startBatteryLoop()
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                // 必须切主线程：Toast 在无 Looper 的 OkHttp 线程会抛异常，
                // 且异常不能逃出监听器，否则连接会被搞断（曾导致"发回复就掉线"）
                mainHandler.post { handleMessage(text) }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                ws = null
                stopBatteryLoop()
                scheduleReconnect("连接失败: ${t.message}")
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                ws = null
                stopBatteryLoop()
                scheduleReconnect("连接已断开")
            }
        })
    }

    private fun handleMessage(text: String) {
        val ctx = context ?: return
        runCatching {
            val obj = JSONObject(text)
            when (obj.optString("type")) {
                "paired" -> {
                    token = obj.optString("token")
                    prefs()?.edit()?.putString("token", token)?.apply()
                    reconnectAttempt = 0
                    statusText?.invoke("配对成功，通知转发已开启")
                }
                "pair_failed" -> {
                    // 电脑端重启过（token 已换）：停止自动重连，提示输入新配对码
                    pairingDead = true
                    statusText?.invoke("配对失效，请在电脑端刷新配对码后重新连接")
                }
                // 电脑端 AI 起草的回复：优先代点通知「直接回复」按钮发进会话，
                // 通知不支持时降级为复制到剪贴板
                "reply", "reply_direct" -> {
                    val reply = obj.optString("text")
                    val app = obj.optString("app")
                    val title = obj.optString("title")
                    if (reply.isNotEmpty()) {
                        val reason =
                            if (app.isNotEmpty()) NotifyService.directReply(app, title, reply) else "未指定目标会话"
                        if (reason == null) {
                            Toast.makeText(ctx, "AI 回复已直接发送", Toast.LENGTH_LONG).show()
                            send(JSONObject().put("type", "reply_result").put("ok", true))
                        } else {
                            val cb =
                                ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                            cb.setPrimaryClip(ClipData.newPlainText("island_reply", reply))
                            Toast.makeText(
                                ctx,
                                "未能直接回复（$reason），已复制到剪贴板，去聊天框粘贴发送吧",
                                Toast.LENGTH_LONG,
                            ).show()
                            send(
                                JSONObject()
                                    .put("type", "reply_result")
                                    .put("ok", false)
                                    .put("reason", reason)
                            )
                        }
                    }
                }
            }
        }.onFailure {
            statusText?.invoke("消息处理异常: ${it.message}")
        }
    }

    /** 连接掉线后的指数退避自动重连（2s → 4s → ... → 30s） */
    private fun scheduleReconnect(reason: String) {
        if (pairingDead || lastParams == null) {
            statusText?.invoke(reason)
            return
        }
        if (reconnectAttempt >= 6) {
            statusText?.invoke("$reason；自动重连失败，请手动重连")
            return
        }
        val delay = min(30_000L, 2000L shl reconnectAttempt)
        reconnectAttempt++
        statusText?.invoke("$reason，${delay / 1000} 秒后自动重连...")
        mainHandler.postDelayed({
            val p = lastParams ?: return@postDelayed
            doConnect(p[1] as String, p[2] as Int, p[3] as String, p[4] as String)
        }, delay)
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
