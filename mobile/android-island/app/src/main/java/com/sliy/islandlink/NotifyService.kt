package com.sliy.islandlink

import android.app.Notification
import android.app.RemoteInput
import android.content.ComponentName
import android.content.Intent
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.json.JSONObject

class NotifyService : NotificationListenerService() {

    companion object {
        /** 系统是否已真正绑定通知监听服务（授权 ≠ 已绑定） */
        @Volatile
        var listenerBound: Boolean = false

        @Volatile
        private var instance: NotifyService? = null

        /** key → 标题+正文：QQ 等会重复 post 同一条通知（样式更新/状态变化），按内容去重 */
        private val seenKeys = LinkedHashMap<String, String>()

        /**
         * 代点通知上的「直接回复」按钮（RemoteInput）把文本发进会话，无需打开 App。
         * app = 包名；title = 会话/联系人名。
         * 成功返回 null，失败返回原因（两轮匹配：先标题精确匹配，再该应用任意通知兜底；
         * 同时检查标准动作和穿戴式扩展动作）。
         */
        fun directReply(app: String, title: String, text: String): String? {
            val svc = instance ?: return "通知监听服务未连接"
            if (!listenerBound) return "通知监听服务未连接"
            val sbns = runCatching { svc.activeNotifications }.getOrNull() ?: return "无法获取当前通知"

            fun titleOf(sbn: StatusBarNotification): String {
                val ex = sbn.notification?.extras ?: return ""
                val t1 = ex.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
                val t2 = ex.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE)?.toString().orEmpty()
                return if (t1.isNotBlank()) t1 else t2
            }

            var candidates = sbns.filter {
                it.packageName == app && (title.isBlank() || titleOf(it) == title)
            }
            // 标题匹配失败兜底：该应用最新的一条带回复按钮的通知（标题可能被应用改写）
            if (candidates.isEmpty()) candidates = sbns.filter { it.packageName == app }
            if (candidates.isEmpty()) return "该应用没有留在通知栏的通知"

            for (sbn in candidates) {
                val notif = sbn.notification ?: continue
                // 标准动作 + 穿戴式扩展动作（部分 App 的回复按钮藏在 WearableExtender 里）
                val stdActions: Array<Notification.Action> = notif.actions ?: emptyArray()
                val actions: List<Notification.Action> =
                    stdActions.toList() + Notification.WearableExtender(notif).actions
                for (action in actions) {
                    val ris = action.remoteInputs ?: continue
                    if (ris.isEmpty()) continue
                    val ai = action.actionIntent ?: continue
                    val sent = runCatching {
                        val intent = Intent()
                        val bundle = Bundle()
                        for (ri in ris) bundle.putCharSequence(ri.resultKey, text)
                        RemoteInput.addResultsToIntent(ris, intent, bundle)
                        ai.send(svc.applicationContext, 0, intent)
                    }
                    if (sent.isSuccess) return null
                }
            }
            return "该通知不带直接回复按钮"
        }
    }

    override fun onListenerConnected() {
        listenerBound = true
        instance = this
    }

    override fun onListenerDisconnected() {
        listenerBound = false
        instance = null
        // 监听被系统断开（省电/权限变动）时主动请求重绑
        runCatching {
            requestRebind(ComponentName(this, NotifyService::class.java))
        }
    }

    override fun onDestroy() {
        listenerBound = false
        instance = null
        seenKeys.clear()
        super.onDestroy()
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

        // 同一条通知重复 post 且内容没变：直接跳过（一条消息只转发一次）
        val sig = "$finalTitle\u0000$body"
        synchronized(seenKeys) {
            if (seenKeys[sbn.key] == sig) return
            seenKeys[sbn.key] = sig
            while (seenKeys.size > 60) {
                val it = seenKeys.entries.iterator()
                if (it.hasNext()) {
                    it.next()
                    it.remove()
                }
            }
        }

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