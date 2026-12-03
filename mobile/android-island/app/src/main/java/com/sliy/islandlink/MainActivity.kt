package com.sliy.islandlink

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.os.Build
import android.os.Bundle
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.TextView

class MainActivity : Activity() {

    private lateinit var hostInput: EditText
    private lateinit var portInput: EditText
    private lateinit var codeInput: EditText
    private lateinit var statusDot: View
    private lateinit var statusText: TextView
    private lateinit var listenState: TextView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        val prefs = getSharedPreferences("island_link", Context.MODE_PRIVATE)

        hostInput = findViewById(R.id.hostInput)
        portInput = findViewById(R.id.portInput)
        codeInput = findViewById(R.id.codeInput)
        statusDot = findViewById(R.id.statusDot)
        statusText = findViewById(R.id.statusText)
        listenState = findViewById(R.id.listenState)

        hostInput.setText(prefs.getString("host", ""))
        portInput.setText(prefs.getString("port", "8787"))

        findViewById<Button>(R.id.btnConnect).setOnClickListener {
            val host = hostInput.text.toString().trim()
            val port = portInput.text.toString().trim().toIntOrNull() ?: 8787
            val code = codeInput.text.toString().trim()
            if (host.isEmpty()) {
                setStatus("请填写电脑地址")
                return@setOnClickListener
            }
            prefs.edit()
                .putString("host", host)
                .putString("port", port.toString())
                .apply()
            setStatus("连接中...")
            WsClient.connect(applicationContext, host, port, code, Build.MODEL ?: "Android")
        }

        // 回到 App 时若已保存过地址且连接已断，用历史 token 静默重连（无需重新输配对码）
        val savedHost = prefs.getString("host", "").orEmpty()
        if (savedHost.isNotEmpty() && !WsClient.connected) {
            val savedPort = prefs.getString("port", "8787")?.toIntOrNull() ?: 8787
            setStatus("连接中...")
            WsClient.connect(applicationContext, savedHost, savedPort, "", Build.MODEL ?: "Android")
        }

        findViewById<Button>(R.id.btnNotif).setOnClickListener {
            startActivity(Intent("android.settings.ACTION_NOTIFICATION_LISTENER_SETTINGS"))
        }

        WsClient.statusText = { s -> runOnUiThread { setStatus(s) } }
        setStatus(if (WsClient.connected) "已连接" else "未连接")
        refreshListenState()
    }

    override fun onResume() {
        super.onResume()
        refreshListenState()
    }

    /** 显示通知监听服务的真实绑定状态：授权给了不代表服务已连上 */
    private fun refreshListenState() {
        val bound = NotifyService.listenerBound
        listenState.text = if (bound) {
            "● 通知监听：已连接"
        } else {
            "● 通知监听：未连接（去开关一次通知读取权限，或重启 App/手机）"
        }
        listenState.setTextColor(
            if (bound) 0xFF3FBF8F.toInt() else 0xFFF5A623.toInt()
        )
    }

    private fun setStatus(text: String) {
        statusText.text = text
        val color = when {
            text.contains("已连接") || text.contains("成功") -> 0xFF3FBF8F.toInt()
            text.contains("连接中") || text.contains("配对") -> 0xFFF5A623.toInt()
            else -> 0xFFC9B2BC.toInt()
        }
        statusDot.backgroundTintList = ColorStateList.valueOf(color)
    }
}
