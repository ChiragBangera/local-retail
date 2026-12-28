package localretail.phone

import android.app.Application
import android.content.Intent
import androidx.core.content.edit
import android.os.Build
import android.os.SystemClock
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.time.LocalTime
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.CancellationException
import localretail.core.CounterBill
import localretail.core.Path
import localretail.core.PhoneException
import localretail.core.Question
import localretail.core.ShopLink
import localretail.core.readInvite

/** Pairing, a live counter or the separate connection test. */
enum class AlertMode { Off, Connected, Always }

enum class Step { Saved, Start, Scan, Connecting, Connected, Counter, Lost }

/** Why the link ended, said in a word or two on the screen. */
enum class Ended { Closed, NotFound, CodeRefused }

/** What the shop PC answered. */
sealed interface Answer<out T> {
    data class Here<T>(val value: T) : Answer<T>
    /** It is not there any more. */
    data object Gone : Answer<Nothing>
    data object Failed : Answer<Nothing>
}

/** Something that happened, newest first: shown as an icon, a word, and the time. */
data class Done(val id: Long, val time: String, val kind: Kind, val title: String = "", val detail: String = "") {
    enum class Kind { Connected, Approved, Refused, Failed }
}

data class LinkState(
    val step: Step = Step.Start,
    /** The code typed, pasted or scanned was not a shop PC's. */
    val badCode: Boolean = false,
    val check: String? = null,
    val demo: Boolean = false,
    val returning: Boolean = false,
    val removing: Boolean = false,
    val notice: String = "",
    val alerts: AlertMode = AlertMode.Off,
    val supportsPush: Boolean = false,
    /** The shop PC can look up older bills and products. */
    val supportsBooks: Boolean = false,
    /** It can say who owes. */
    val supportsDues: Boolean = false,
    val supportsStitching: Boolean = false,
    val registering: Boolean = false,
    val alertsBlocked: Boolean = false,
    val lastContact: Long = 0,
    val bill: CounterBill? = null,
    val shop: String = "",
    val path: Path = Path.FINDING,
    /** The last messages there and back, in milliseconds, oldest first. */
    val times: List<Long> = emptyList(),
    val done: List<Done> = emptyList(),
    /** A question from the counter waiting for the owner's answer. */
    val question: Question? = null,
    val answering: Boolean = false,
    val ended: Ended = Ended.Closed,
)

/** The diagnostic question path and versioned counter decisions are independent. */
class LinkModel(app: Application) : AndroidViewModel(app) {
    private val appContext = app
    private val pairing = PairingStore(app)
    private var tapped: String? = null
    private var registration: Job? = null
    private val alerts = ApprovalAlerts(app)
    private val contact = app.getSharedPreferences("connection", Application.MODE_PRIVATE)
    private var lastContact = contact.getLong("lastContact", 0)
    private var visible = false
    private fun home() = if (pairing.saved) LinkState(step = Step.Saved, lastContact = lastContact) else LinkState()
    private val _state = MutableStateFlow(home())
    private var following = false
    val state: StateFlow<LinkState> = _state
    private val updates = Updates(app, viewModelScope)
    internal val update: StateFlow<AppUpdate> = updates.state

    private var link: ShopLink? = null
    private var lastCode: String? = null
    private var work: List<Job> = emptyList()
    private var nextId = 0L

    /** How the shop PC names this phone. */
    private val phoneName: String = run {
        val maker = Build.MANUFACTURER.replaceFirstChar { it.uppercase() }
        if (Build.MODEL.startsWith(maker, ignoreCase = true)) Build.MODEL else "$maker ${Build.MODEL}"
    }

    fun visible(value: Boolean) {
        visible = value
        if (value) {
            askIfSent()
            viewModelScope.launch(Dispatchers.IO) { BillFile.clear(appContext.cacheDir) }
            updates.look()
            alerts.pending(false)
            if (pairing.saved && PushInbox.enabled(appContext) && alerts.available()) {
                AlertService.start(appContext)
            }
            val current = _state.value
            if (current.alerts != AlertMode.Off && !alerts.available()) {
                alerts.stop()
                appContext.stopService(Intent(appContext, AlertService::class.java))
                _state.update { it.copy(alertsBlocked = true,
                    alerts = if (current.alerts == AlertMode.Connected) AlertMode.Off else current.alerts) }
            }
            current.bill?.review?.let { PushInbox.seen(appContext, it.alertId) }
            if (_state.value.alertsBlocked && alerts.available()) _state.update { it.copy(alertsBlocked = false) }
        }
    }

    fun updateApp() = updates.install { visible }

    fun openApproval(ref: String) {
        if (!pairing.saved || _state.value.removing) return
        // Reconnect even if the old activity is still in memory. Do not let
        // a stale screen or a different queued request answer this alert.
        startOver()
        tapped = ref
        reconnect()
    }

    fun setAlerts(mode: AlertMode) {
        val current = link ?: return
        if (!following || _state.value.step != Step.Counter || !visible) return
        if (mode != AlertMode.Off && !alerts.available()) {
            _state.update { it.copy(alertsBlocked = true) }
            return
        }
        if (mode == AlertMode.Always) {
            if (!pairing.saved || !_state.value.supportsPush || _state.value.bill?.state == "Locked") {
                _state.update { it.copy(notice = "Check PC connection") }
                return
            }
            alerts.stop()
            register(current)
            return
        }
        registration?.cancel()
        if (PushInbox.instance(appContext) != null) {
            PushInbox.forget(appContext)
            contact.edit { putBoolean("removePush", true) }
            clearSubscription(current)
        }
        val active = mode == AlertMode.Connected && alerts.start()
        if (!active) alerts.stop()
        _state.update { it.copy(alerts = if (active) AlertMode.Connected else AlertMode.Off,
            alertsBlocked = mode == AlertMode.Connected && !active, registering = false, notice = "") }
    }

    private fun clearSubscription(current: ShopLink) {
        work = work + viewModelScope.launch {
            if (sendSubscription(current, "", "", "") && link === current) {
                contact.edit { remove("removePush") }
            }
        }
    }

    private suspend fun sendSubscription(current: ShopLink, url: String, key: String, auth: String): Boolean =
        try {
            current.setPush(url, key, auth)
        } catch (_: PhoneException) {
            false
        } catch (_: IllegalStateException) {
            false
        }

    private fun register(current: ShopLink) {
        registration?.cancel()
        _state.update { it.copy(registering = true, alertsBlocked = false, notice = "") }
        registration = viewModelScope.launch {
            try {
                val (keys, sealed) = withContext(Dispatchers.IO) {
                    val saved = PushInbox.record(appContext)
                    if (saved != null) pairing.readAlerts(saved) to saved
                    else WebPush.create().let { it to pairing.protectAlerts(it) }
                }
                check(sendSubscription(current, keys.endpoint, keys.public, keys.auth))
                if (current !== link) return@launch
                PushInbox.confirm(appContext, sealed)
                contact.edit { remove("removePush") }
                val running = AlertService.start(appContext)
                _state.update { it.copy(alerts = AlertMode.Always, registering = false,
                    notice = if (running || !visible) "" else "Check notification settings",
                    alertsBlocked = !running && visible) }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                if (current !== link) return@launch
                val mode = if (PushInbox.enabled(appContext)) AlertMode.Always else AlertMode.Off
                _state.update { it.copy(alerts = mode, registering = false, notice = "Check alerts · Try again") }
            }
        }
    }

    private fun heardFromShop() {
        val now = System.currentTimeMillis()
        if (now / 60_000 != lastContact / 60_000) contact.edit { putLong("lastContact", now) }
        lastContact = now
    }

    fun scan() = _state.update { it.copy(step = Step.Scan, badCode = false) }

    fun clearCodeError() = _state.update { it.copy(badCode = false) }

    fun closeScan() = _state.update { it.copy(step = Step.Start) }

    /** A code typed, pasted or scanned: connect if it is a shop PC's, else mark it as wrong. */
    fun useCode(text: String) {
        if (_state.value.step !in listOf(Step.Start, Step.Scan, Step.Lost)) return
        val code = text.trim()
        val shop = try {
            readInvite(code).shop
        } catch (e: PhoneException) {
            _state.update { it.copy(step = Step.Start, badCode = true) }
            return
        }
        lastCode = code
        forgetPc()
        _state.value = LinkState(step = Step.Connecting, shop = shop)
        work = listOf(viewModelScope.launch { connect(code) })
    }

    fun reconnect() {
        if (_state.value.step != Step.Saved || _state.value.removing) return
        _state.value = LinkState(step = Step.Connecting, returning = true)
        work = listOf(viewModelScope.launch { connect(null) })
    }

    fun forget() {
        if (_state.value.step != Step.Saved || _state.value.removing) return
        forgetPc()
        _state.value = LinkState(step = Step.Saved, removing = true, notice = "Removing…")
        viewModelScope.launch {
            try {
                withContext(Dispatchers.IO) { pairing.forget() }
                PushInbox.forget(appContext)
                lastContact = 0
                contact.edit { clear() }
                startOver()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                _state.value = home().copy(notice = "Couldn’t remove PC")
            }
        }
    }

    private suspend fun connect(code: String?) {
        val l = try {
            if (code != null) ShopLink.connect(code, phoneName)
            else {
                val record = withContext(Dispatchers.IO) { pairing.read() }
                try { ShopLink.reconnect(record, phoneName) } finally { record.fill(0) }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: PhoneException) {
            end(e)
            return
        } catch (_: Exception) {
            _state.value = home().copy(notice = "Forget PC and link again")
            return
        }
        link = l
        val check = l.checkNumber()
        if (check != null) {
            lastCode = null
            _state.value = LinkState(step = Step.Counter, check = check, returning = code == null, demo = l.isDemo(), path = l.path(), supportsPush = l.supportsPush(), supportsBooks = l.supportsBooks(), supportsDues = l.supportsDues(), supportsStitching = l.supportsStitching())
            work = work + viewModelScope.launch { pingEvery(l) }
            return
        }
        _state.update { it.copy(step = Step.Connected, shop = l.shop(), path = l.path(), done = listOf(Done(nextId++, now(), Done.Kind.Connected))) }
        work = work + viewModelScope.launch { pingEvery(l) } + viewModelScope.launch { listen(l) }
    }

    // A real counter starts consuming bills only after the system credential check.
    fun unlocked() {
        val l = link ?: return
        if (following || _state.value.step != Step.Counter) return
        following = true
        work = work + viewModelScope.launch { follow(l) }
    }

    /**
     * Asks the shop PC, which reads its own data each time. A late reply cannot cross a
     * disconnect, a screen lock or a change of shop.
     */
    suspend fun <T : Any> ask(read: suspend ShopLink.() -> T): Answer<T> {
        val current = link ?: return Answer.Failed
        fun available() = link === current && following && _state.value.bill?.let { it.state != "Locked" } == true
        if (!available()) return Answer.Failed
        return try {
            val result = withContext(Dispatchers.Default) { current.read() }
            if (available()) Answer.Here(result) else Answer.Failed
        } catch (e: CancellationException) {
            throw e
        } catch (e: PhoneException) {
            if (e.message == "Not found") Answer.Gone else Answer.Failed
        } catch (_: IllegalStateException) {
            // The native handle can be disposed while a cancelled request is starting.
            Answer.Failed
        }
    }

    /** When the app itself opened WhatsApp, so coming straight back finds the bill still open. */
    var sentAt = 0L
        private set

    fun sending() {
        sentAt = SystemClock.elapsedRealtime()
        viewModelScope.launch {
            delay(BillFile.KEPT_MS)
            withContext(Dispatchers.IO) { BillFile.clear(appContext.cacheDir) }
        }
    }

    /**
     * The customer whose reminder opened in WhatsApp: a key, never a name or a number. It is
     * kept in memory over a lock or a lost connection, so the question comes back after it.
     */
    private var opened: String? = null
    private val _asking = MutableStateFlow<String?>(null)

    /** The customer to ask "Reminder sent?" about. */
    val asking: StateFlow<String?> = _asking

    fun reminding(key: String) {
        opened = key
        viewModelScope.launch {
            // On half the screen beside WhatsApp the app never leaves, so nothing brings it back.
            delay(3_000)
            if (visible) askIfSent()
        }
    }

    private fun askIfSent() {
        _asking.value = opened ?: return
        opened = null
    }

    fun answered() {
        _asking.value = null
    }

    /** What is being typed in Tailoring. */
    internal val drafts = TailoringDrafts()

    /** Another PC, or none: nothing that belongs to this one stays. */
    private fun forgetPc() {
        opened = null
        _asking.value = null
        drafts.clear()
    }

    /** Tells the shop PC the reminder went. Saying it again is safe: it keeps one a day. */
    suspend fun reminded(key: String): Boolean = (ask { reminded(key) } as? Answer.Here)?.value == true

    suspend fun review(version: String, action: ReviewAction): String {
        val current = link ?: return "Disconnected"
        if (!following || state.value.bill?.review?.version != version) return "Request closed"
        return try {
            withContext(Dispatchers.IO) {
                when (action) {
                    is ReviewAction.Discount -> current.discount(version, action.line.toUInt(), action.value)
                    is ReviewAction.Decide -> current.decide(version, action.approve, action.reason)
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: PhoneException) {
            "Check connection"
        } catch (_: IllegalStateException) {
            "Disconnected"
        }
    }

    private suspend fun follow(l: ShopLink) {
        var save = !_state.value.returning
        var sync = true
        try {
            while (link === l) {
                val bill = l.nextBill()
                if (link !== l) return
                if (save) {
                    save = false
                    val record = l.pairing()
                    try {
                        withContext(Dispatchers.IO) { pairing.save(requireNotNull(record)) }
                    } catch (e: CancellationException) {
                        throw e
                    } catch (_: Exception) {
                        _state.update { it.copy(notice = "Pairing unsaved · Remove phone on PC") }
                    }
                }
                if (link === l) {
                    heardFromShop()
                    val wanted = tapped
                    tapped = null
                    if (wanted != null && wanted != bill.review?.alertId) {
                        stop()
                        _state.value = home().copy(notice = if (bill.state == "Locked") "Counter locked" else "Request closed")
                        return
                    }
                    if (visible) bill.review?.let { PushInbox.seen(appContext, it.alertId) }
                    if (sync && bill.state != "Locked") {
                        sync = false
                        when {
                            contact.getBoolean("removePush", false) -> clearSubscription(l)
                            PushInbox.enabled(appContext) && _state.value.supportsPush && alerts.available() -> register(l)
                            PushInbox.enabled(appContext) -> _state.update {
                                it.copy(alerts = AlertMode.Always, alertsBlocked = !alerts.available())
                            }
                        }
                    }
                    alerts.pending(!visible && bill.review != null && bill.state != "Locked")
                    _state.update { it.copy(bill = bill) }
                }
            }
        } catch (e: PhoneException) {
            if (link === l) end(e)
        }
    }

    /** A message there and back every 3 seconds keeps the link open and times it. */
    private suspend fun pingEvery(l: ShopLink) {
        while (true) {
            if (!ping(l)) return
            delay(3_000)
        }
    }

    /** One message there and back; false when the link is gone. */
    private suspend fun ping(l: ShopLink): Boolean {
        return try {
            val p = l.ping()
            if (link !== l) return false
            if (_state.value.step == Step.Counter) {
                if (following && _state.value.bill != null) heardFromShop()
                if (_state.value.path != p.path) _state.update { it.copy(path = p.path) }
            } else if (_state.value.step == Step.Connected) {
                _state.update { it.copy(path = p.path, times = (it.times + p.tookMs.toLong()).takeLast(MAX_TIMES)) }
            }
            true
        } catch (e: PhoneException) {
            if (link === l) end(e)
            false
        }
    }

    fun pingNow() {
        val l = link ?: return
        viewModelScope.launch { ping(l) }
    }

    /** Waits for the counter's questions. */
    private suspend fun listen(l: ShopLink) {
        while (true) {
            val q = try {
                l.nextQuestion()
            } catch (e: PhoneException) {
                end(e)
                return
            }
            _state.update { it.copy(question = q) }
        }
    }

    fun answer(approve: Boolean) {
        val l = link ?: return
        val q = _state.value.question ?: return
        if (_state.value.answering || _state.value.step != Step.Connected) return
        _state.update { it.copy(answering = true) }
        viewModelScope.launch {
            val kind = try {
                l.answer(q.id, approve)
                if (approve) Done.Kind.Approved else Done.Kind.Refused
            } catch (e: PhoneException) {
                Done.Kind.Failed
            }
            _state.update { it.copy(question = null, answering = false, done = (listOf(Done(nextId++, now(), kind, q.title, q.detail)) + it.done).take(MAX_DONE)) }
        }
    }

    fun tryAgain() {
        val code = lastCode ?: return startOver()
        useCode(code)
    }

    fun startOver() {
        stop()
        lastCode = null
        _state.value = home()
    }

    private fun end(e: PhoneException) {
        stop()
        val words = e.message.orEmpty()
        val ended = when {
            words.contains("did not let") -> Ended.CodeRefused
            words.contains("did not answer") -> Ended.NotFound
            else -> Ended.Closed
        }
        _state.value = if (pairing.saved) {
            val message = when (ended) {
                Ended.NotFound -> "Can’t reach shop PC"
                Ended.CodeRefused -> "Check pairing on PC"
                Ended.Closed -> "Disconnected"
            }
            home().copy(notice = message)
        } else LinkState(step = Step.Lost, ended = ended, check = _state.value.check)
    }

    private fun stop() {
        tapped = null
        registration?.cancel()
        alerts.stop()
        following = false
        work.forEach { it.cancel() }
        work = emptyList()
        link?.let { l -> CoroutineScope(Dispatchers.IO).launch { l.disconnect(); l.destroy() } }
        link = null
    }

    override fun onCleared() = stop()

    private fun now(): String = LocalTime.now().format(TIME)

    private companion object {
        val TIME: DateTimeFormatter = DateTimeFormatter.ofPattern("HH:mm")
        const val MAX_TIMES = 24
        const val MAX_DONE = 20
    }
}
