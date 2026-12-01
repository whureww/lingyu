package com.sliy.islandlink

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView

class MainActivity : Activity() {

    private lateinit var hostInput: EditText
    private lateinit var portInput: EditText
    private lateinit var codeInput: EditText
    private lateinit var statusView: TextView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val prefs = getSharedPreferences("island_link", Context.MODE_PRIVATE)

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(48, 64, 48, 48)
        }

        fun addLabel(text: String): TextView = TextView(this@MainActivity).apply {
            this.text = text
            setPadding(0, 24, 0, 8)
            root.addView(this)
        }

        addLabel("电脑地址（灵动岛手机卡片里显示的 IP）")
        hostInput = EditText(this).apply {
            hint = "192.168.1.100"
            setText(prefs.getString("host", ""))
            root.addView(this)
        }

        addLabel("端口")
        portInput = EditText(this).apply {
            hint = "8787"
            setText(prefs.getString("port", "8787"))
            inputType = android.text.InputType.TYPE_CLASS_NUMBER
            root.addView(this)
        }

        addLabel("配对码")
        codeInput = EditText(this).apply {
            hint = "6 位数字"
            inputType = android.text.InputType.TYPE_CLASS_NUMBER
            root.addView(this)
        }

        val connectBtn = Button(this).apply {
            text = "连接并配对"
            setOnClickListener {
                val host = hostInput.text.toString().trim()
                val port = portInput.text.toString().trim().toIntOrNull() ?: 8787
                val code = codeInput.text.toString().trim()
                if (host.isEmpty() || code.isEmpty()) {
                    setStatus("请填写地址和配对码")
                    return@setOnClickListener
                }
                prefs.edit()
                    .putString("host", host)
                    .putString("port", port.toString())
                    .apply()
                setStatus("连接中...")
                WsClient.connect(applicationContext, host, port, code, Build.MODEL ?: "Android")
            }
            root.addView(this)
        }

        val notifBtn = Button(this).apply {
            text = "打开通知读取权限设置"
            setOnClickListener {
                startActivity(Intent("android.settings.ACTION_NOTIFICATION_LISTENER_SETTINGS"))
            }
            root.addView(this)
        }

        statusView = TextView(this).apply {
            setPadding(0, 40, 0, 0)
            gravity = Gravity.CENTER
            root.addView(this)
        }

        setContentView(root)

        WsClient.statusText = { s -> runOnUiThread { setStatus(s) } }
        setStatus(if (WsClient.connected) "已连接" else "未连接")
    }

    private fun setStatus(text: String) {
        statusView.text = text
    }
}
