package com.sliy.islandlink

import android.app.Notification
import android.content.ComponentName
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.json.JSONObject

class NotifyService : NotificationListenerService() {

    companion object {
        /** 系统是否已真正绑定通知监听服务（授权 ≠ 已绑定） */
        @Volatile
        var listenerBound: Boolean = false
    }

    override fun onListenerConnected() {
        listenerBound = true
    }

    override fun onListenerDisconnected() {
        listenerBound = false
        // 监听被系统断开（省电/权限变动）时主动请求重绑
        runCatching {
            requestRebind(ComponentName(this, NotifyService::class.java))
        }
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        if (!WsClient.connected) return
        if (sbn.packageName == packageName) return

        val extras = sbn.notification?.extras ?: return
        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        var body = extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString().orEmpty()
        if (body.isBlank()) body = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        // 聊天类 App（QQ/微信等）多用 MessagingStyle：真实消息在 EXTRA_MESSAGES 的 bundle 里
        if (body.isBlank()) {
            val msgs = extras.get(Notification.EXTRA_MESSAGES) as? List<*>
            if (msgs != null) {
                for (m in msgs.reversed()) {
                    val t = (m as? Bundle)?.getCharSequence("text")?.toString().orEmpty()
                    if (t.isNotBlank()) {
                        body = t
                        break
                    }
                }
            }
        }
        val finalTitle = title.ifBlank {
            extras.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE)?.toString().orEmpty()
        }
        if (finalTitle.isBlank() && body.isBlank()) {
            body = sbn.notification.tickerText?.toString().orEmpty()
        }
        if (finalTitle.isBlank() && body.isBlank()) return

        val ongoing = (sbn.notification.flags and Notification.FLAG_ONGOING_EVENT) != 0
        if (ongoing) return

        val json = JSONObject()
            .put("type", "notify")
            .put("app", sbn.packageName)
            .put("title", finalTitle)
            .put("text", body)
        WsClient.send(json)
    }
}
