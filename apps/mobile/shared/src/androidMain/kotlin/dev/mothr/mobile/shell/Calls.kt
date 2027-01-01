package dev.mothr.mobile.shell

import android.annotation.SuppressLint
import android.content.ComponentName
import android.content.Context
import android.graphics.drawable.Icon
import android.media.AudioManager
import android.net.Uri
import android.os.Bundle
import android.telecom.Connection
import android.telecom.ConnectionRequest
import android.telecom.DisconnectCause
import android.telecom.PhoneAccount
import android.telecom.PhoneAccountHandle
import android.telecom.TelecomManager
import android.util.Log

/**
 * A chat that rings is an incoming call to Android, made the way calling apps make theirs: through
 * Telecom, as a call the app shows and plays itself ("self-managed"). So a headset, a watch or a
 * car can take or decline it, the volume and power keys silence it, and it takes its turn with
 * real calls. Nobody is on the line: answering opens the chat.
 */
internal object Calls {
    private const val SCHEME = "mothr"
    private const val EXTRA_KEY = "dev.mothr.mobile.KEY"

    private fun account(app: Context) = PhoneAccountHandle(ComponentName(app, CallService::class.java), "chats")

    /** Something is being said on the phone; an agent doesn't ring into that. */
    fun talking(app: Context) = when (app.getSystemService(AudioManager::class.java).mode) {
        AudioManager.MODE_IN_CALL, AudioManager.MODE_IN_COMMUNICATION -> true
        else -> false
    }

    /**
     * Ask Android to let [key] ring. It answers through [CallService]; `false` when this device has
     * no calls at all (a tablet, say).
     */
    @SuppressLint("MissingPermission") // MANAGE_OWN_CALLS, which is given at install.
    fun ring(app: Context, key: String, title: String): Boolean = try {
        val telecom = app.getSystemService(TelecomManager::class.java) ?: return false
        val account = account(app)
        telecom.registerPhoneAccount(
            PhoneAccount.builder(account, "Mothr")
                .setCapabilities(PhoneAccount.CAPABILITY_SELF_MANAGED)
                .addSupportedUriScheme(SCHEME)
                .setIcon(Icon.createWithResource(app, R.drawable.ic_stat_question))
                .build(),
        )
        val call = Bundle().apply {
            putString(EXTRA_KEY, key)
            putString(EXTRA_TITLE, title)
        }
        telecom.addNewIncomingCall(
            account,
            Bundle().apply {
                putParcelable(TelecomManager.EXTRA_INCOMING_CALL_ADDRESS, Uri.fromParts(SCHEME, "chat", null))
                putBundle(TelecomManager.EXTRA_INCOMING_CALL_EXTRAS, call)
            },
        )
        true
    } catch (e: RuntimeException) {
        // No telephony stack, or a maker's own rules about who may call.
        Log.w("mothr", "no calls here", e)
        false
    }

    fun key(request: ConnectionRequest?) = request?.extra(EXTRA_KEY)
    fun title(request: ConnectionRequest?) = request?.extra(EXTRA_TITLE)

    private const val EXTRA_TITLE = "dev.mothr.mobile.TITLE"

    private fun ConnectionRequest.extra(name: String) =
        extras?.getString(name) ?: extras?.getBundle(TelecomManager.EXTRA_INCOMING_CALL_EXTRAS)?.getString(name)
}

/** Android's side of a ringing chat. [Ringing] keeps what it is about. */
class CallService : android.telecom.ConnectionService() {
    override fun onCreateIncomingConnection(account: PhoneAccountHandle?, request: ConnectionRequest?): Connection {
        val key = Calls.key(request)
        // Answered, or the process was restarted, while Android was asking.
        if (key == null || Ringing.instance?.current?.key != key) {
            return Connection.createFailedConnection(DisconnectCause(DisconnectCause.ANSWERED_ELSEWHERE))
        }
        return ChatCall(key).apply {
            connectionProperties = Connection.PROPERTY_SELF_MANAGED
            audioModeIsVoip = true
            setAddress(request?.address, TelecomManager.PRESENTATION_ALLOWED)
            setCallerDisplayName(Calls.title(request), TelecomManager.PRESENTATION_ALLOWED)
            setRinging()
            Ringing.instance?.connected(this)
        }
    }

    /** Another call rings already, or Android won't have this one. */
    override fun onCreateIncomingConnectionFailed(account: PhoneAccountHandle?, request: ConnectionRequest?) {
        Calls.key(request)?.let { Ringing.instance?.refused(it) }
    }
}

internal class ChatCall(val key: String) : Connection() {
    override fun onShowIncomingCallUi() {
        Ringing.instance?.rings(key)
    }

    /** From a headset, a watch or a car. */
    override fun onAnswer() {
        Ringing.instance?.answered(key)
    }

    override fun onAnswer(videoState: Int) = onAnswer()

    override fun onReject() {
        Ringing.instance?.silence(key)
    }

    override fun onDisconnect() = onReject()
    override fun onAbort() = onReject()

    /** The volume or the power key. */
    override fun onSilence() {
        Ringing.instance?.silence(key, look = true)
    }

    fun end(why: Int) {
        if (state == STATE_DISCONNECTED) return
        setDisconnected(DisconnectCause(why))
        destroy()
    }
}
