package localretail.phone

import localretail.core.Garment
import localretail.core.Taken
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MeasureTest {
    private fun kurta(points: List<String>, vararg last: Pair<String, String>) = Garment("1", "Kurta", points, last.map { Taken(it.first, it.second) }, "")

    @Test
    fun aFractionGoesOnTheNumberOrInPlaceOfTheOneItHas() {
        assertEquals("15½", withFraction("15", '½'))
        assertEquals("15¾", withFraction("15½", '¾'))
        assertEquals("½", withFraction("", '½'))
        assertEquals("15¼", withFraction("15 ", '¼'))
    }

    @Test
    fun aMobileIsTenDigitsHoweverItIsTyped() {
        assertEquals("9845000001", tenDigits("+91 98450 00001"))
        assertEquals("9845000001", tenDigits("098450-00001"))
        assertEquals("9145000001", tenDigits("9145000001"))
        assertEquals(null, tenDigits("98450"))
    }

    @Test
    fun theLastNumbersAreFilledInAndOnlyAChangeIsAskedAbout() {
        val m = Measuring()
        m.choose(kurta(listOf("Length", "Chest"), "length" to "42", "Seam" to "4"))
        assertFalse(m.dirty)
        assertEquals("what is no longer measured is not sent", listOf(Taken("Length", "42")), m.taken)
        m.typed["Chest"] = androidx.compose.ui.text.input.TextFieldValue(" 38 ")
        assertTrue(m.dirty)
        assertEquals(listOf(Taken("Length", "42"), Taken("Chest", "38")), m.taken)
    }

    @Test
    fun whatWasTypedOutlivesAChangeOnThePc() {
        val before = kurta(listOf("Length", "Chest", "Seam"), "Length" to "42", "Chest" to "38")
        val typed = mapOf("Length" to "42", "Chest" to "39", "Seam" to "4")
        // Measured again on the PC: his own change stays, the untouched one follows.
        assertEquals(mapOf("Length" to "43", "Chest" to "39", "Seam" to "4"), carry(before, typed, kurta(listOf("Length", "Chest", "Seam"), "Length" to "43", "Chest" to "40")))
        // A point renamed takes its number along; one taken off goes.
        val now = kurta(listOf("Full Chest", "Length", "Neck"), "Length" to "42", "Full Chest" to "38")
        assertEquals(mapOf("Full Chest" to "39", "Length" to "42", "Neck" to ""), carry(before, typed, now, mapOf("Chest" to "Full Chest", "Length" to "Length")))
    }

    @Test
    fun aGarmentIsChangedOnlyWhenSomethingIs() {
        val d = GarmentDraft(kurta(listOf("Length", "Seam", "Chest")), true)
        assertFalse(d.dirty)
        d.add()
        assertFalse("an empty one is nothing", d.dirty)
        d.up(d.rows[2])
        d.rows.removeAll { it.was == "Seam" }
        d.rows[1].name = "Chest Round"
        assertTrue(d.dirty)
        assertEquals(listOf("Length" to "Length", "Chest" to "Chest Round"), d.points.map { it.was to it.name })
    }
}
