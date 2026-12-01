package com.sliy.islandlink

import android.app.Notification
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.json.JSONObject

class NotifyService : NotificationListenerService() {

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        if (!WsClient.connected) return
        if (sbn.packageName == packageName) return

        val extras = sbn.notification?.extras ?: return
        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        val text = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString().orEmpty()
        val bigText = extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString().orEmpty()
        val body = bigText.ifBlank { text }
        if (title.isBlank() && body.isBlank()) return

        val ongoing = (sbn.notification.flags and Notification.FLAG_ONGOING_EVENT) != 0
        if (ongoing) return

        val json = JSONObject()
            .put("type", "notify")
            .put("app", sbn.packageName)
            .put("title", title)
            .put("text", body)
        WsClient.send(json)
    }
}
