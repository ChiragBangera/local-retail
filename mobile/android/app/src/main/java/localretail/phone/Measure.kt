package localretail.phone

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import localretail.core.Garment
import localretail.core.OrderJob
import localretail.core.OrderSheet
import localretail.core.Person
import localretail.core.Point
import localretail.core.Saved
import localretail.core.Taken

/** The PC's word for "someone changed this there since you saw it". */
internal const val CHANGED = "Changed on the PC"

private const val NOT_SAVED = "Couldn’t save · Try again"

/**
 * What the owner is typing on the Tailoring pages. It is kept in memory over the app's lock and a
 * lost connection, because a customer standing there is not measured twice; never on the phone's
 * storage, and gone when it is saved, discarded, or another PC is linked.
 */
@Stable
internal class TailoringDrafts {
    var measure by mutableStateOf<Measuring?>(null)
    var points by mutableStateOf<GarmentDraft?>(null)

    fun clear() {
        measure = null
        points = null
    }
}

/** One customer being measured, or a garment on an order being corrected. */
@Stable
internal class Measuring() {
    enum class Step { Who, New, Garment, Numbers, Saved }

    var step by mutableStateOf(Step.Who)
    var search by mutableStateOf("")
    /** A customer the shop has; none for a new one, who has the name and mobile below. */
    var person by mutableStateOf<Person?>(null)
    var name by mutableStateOf("")
    var mobile by mutableStateOf("")
    var garment by mutableStateOf<Garment?>(null)
    /** What is in each box. */
    val typed = mutableStateMapOf<String, TextFieldValue>()

    /** The order and the garment on it that is corrected; empty when only the customer is measured. */
    var order = ""
        private set
    var job = ""
        private set

    constructor(sheet: OrderSheet, on: OrderJob) : this() {
        order = sheet.row.key
        job = on.key
        name = sheet.row.customer
        choose(asGarment(on))
    }

    val who get() = person?.name ?: name

    /** Opens the numbers of a garment, with the last ones filled in. */
    fun choose(next: Garment) {
        garment = next
        fill(next.points.associateWith(next::lastOf))
        step = Step.Numbers
    }

    /** The garment read again: what was typed stays, everything else is as the PC has it now. */
    fun again(now: Garment, renamed: Map<String, String> = emptyMap()) {
        val before = garment ?: return choose(now)
        val kept = carry(before, typed.mapValues { it.value.text }, now, renamed)
        garment = now
        fill(kept)
    }

    private fun fill(values: Map<String, String>) {
        typed.clear()
        for ((point, value) in values) typed[point] = TextFieldValue(value, TextRange(value.length))
    }

    /** The numbers to save, without the empty boxes. */
    val taken get() = garment?.points.orEmpty().map { Taken(it, typed[it]?.text.orEmpty().trim()) }.filter { it.value.isNotEmpty() }

    val dirty get() = step == Step.Numbers && garment?.let { g -> g.points.any { typed[it]?.text.orEmpty().trim() != g.lastOf(it) } } == true
}

internal fun asGarment(j: OrderJob) = Garment(j.key, j.garment, j.points, j.measured, "")

internal fun Garment.lastOf(point: String) = last.find { it.point.equals(point, ignoreCase = true) }?.value.orEmpty()

/** Numbers typed for a garment as it was, put into the garment as it is now. */
internal fun carry(before: Garment, typed: Map<String, String>, now: Garment, renamed: Map<String, String> = emptyMap()): Map<String, String> =
    now.points.associateWith { point ->
        val was = renamed.entries.find { it.value == point }?.key ?: point
        val text = typed[was]
        if (text != null && text.trim() != before.lastOf(was)) text else now.lastOf(point)
    }

private const val FRACTIONS = "¼½¾"

/** A quarter, half or three quarters put on the number: in place of the one it has. */
internal fun withFraction(text: String, fraction: Char): String {
    val whole = text.trimEnd()
    return if (whole.lastOrNull()?.let { it in FRACTIONS } == true) whole.dropLast(1) + fraction else whole + fraction
}

/** Ten digits however they were typed or pasted: "+91 98450 00001", "098450 00001". */
internal fun tenDigits(typed: String): String? {
    val digits = typed.filter { it in '0'..'9' }
    val number = when {
        digits.length == 12 && digits.startsWith("91") -> digits.drop(2)
        digits.length == 11 && digits.startsWith("0") -> digits.drop(1)
        else -> digits
    }
    return number.takeIf { it.length == 10 }
}

/** A garment and its points while they are being changed; none shown for a new one. */
@Stable
internal class GarmentDraft(val shown: Garment?, val canRemove: Boolean) {
    /** One point: the name it has now on the PC (empty for a new one) and the one typed. */
    class Row(val id: Int, val was: String, name: String) {
        var name by mutableStateOf(name)
    }

    var name by mutableStateOf(shown?.name.orEmpty())
    val rows = mutableStateListOf<Row>().apply { shown?.points?.forEachIndexed { i, p -> add(Row(i, p, p)) } }
    private var next = rows.size

    fun add(): Row = Row(next++, "", "").also(rows::add)

    fun up(row: Row) {
        val at = rows.indexOf(row)
        if (at > 0) { rows.removeAt(at); rows.add(at - 1, row) }
    }

    val points get() = rows.map { Point(it.was, it.name.trim()) }.filter { it.name.isNotEmpty() }

    val dirty get() = name.trim() != shown?.name.orEmpty() || points.map { it.name } != shown?.points.orEmpty()
}

/** `null` when the PC saved it, else why not. */
private fun Answer<Saved>.problem(): String? = when (this) {
    is Answer.Here -> value.why.takeIf { !value.ok }?.ifEmpty { NOT_SAVED }
    else -> NOT_SAVED
}

/** Saves the numbers on the PC. Safe to press again when the answer was lost on the way. */
internal suspend fun LinkModel.save(m: Measuring): String? {
    val garment = m.garment ?: return NOT_SAVED
    val taken = m.taken
    val answer = ask {
        if (m.order.isNotEmpty()) measureJob(m.order, m.job, garment.last, taken)
        else measure(m.person?.key.orEmpty(), m.name.trim(), m.mobile, garment.key, garment.last, taken)
    }
    if (answer is Answer.Here && answer.value.ok && m.order.isEmpty() && m.person == null) {
        // From now on they are a customer the shop has.
        m.person = Person(answer.value.key, m.name.trim(), m.mobile.takeLast(4))
    }
    return answer.problem()
}

/** Reads the garment again after it changed on the PC, keeping what was typed. */
internal suspend fun LinkModel.readAgain(m: Measuring, renamed: Map<String, String> = emptyMap()): Boolean {
    val garment = m.garment ?: return false
    val now = if (m.order.isNotEmpty()) {
        (ask { order(m.order) } as? Answer.Here)?.value?.jobs?.find { it.key == m.job }?.let(::asGarment)
    } else {
        (ask { garments(m.person?.key.orEmpty()) } as? Answer.Here)?.value?.find { it.key == garment.key }
    } ?: return false
    m.again(now, renamed)
    return true
}

/** Saves a garment's name and points, and follows them into the numbers being typed for it. */
internal suspend fun LinkModel.save(d: GarmentDraft): String? {
    val points = d.points
    val answer = ask { saveGarment(d.shown?.key.orEmpty(), d.shown?.name.orEmpty(), d.shown?.points.orEmpty(), d.name.trim(), points) }
    answer.problem()?.let { return it }
    val m = drafts.measure
    if (m != null && m.order.isEmpty() && d.shown != null && m.garment?.key == d.shown.key) {
        // The PC writes names its own way ("full length" becomes "Full Length"), so its list
        // is read back and matched by place.
        val now = (ask { garments("") } as? Answer.Here)?.value?.find { it.key == d.shown.key }?.points.orEmpty()
        val renamed = points.zip(now).filter { (p, _) -> p.was.isNotEmpty() }.associate { (p, name) -> p.was to name }
        readAgain(m, renamed)
    }
    return null
}

internal suspend fun LinkModel.remove(garment: Garment): String? = ask { removeGarment(garment.key, garment.name) }.problem()
