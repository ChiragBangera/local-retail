package localretail.phone

import kotlinx.coroutines.runBlocking
import localretail.core.DueRow
import localretail.core.DuesPage
import org.junit.Assert.assertEquals
import org.junit.Test

class DuesTest {
    private fun row(i: Int) = DueRow("$i", "Made Up $i", "₹$i", "$i days", "", false)

    /** A shop PC with these customers owing, 40 to a page. */
    private fun shop(owing: List<DueRow>): suspend (UInt) -> DuesPage =
        { skip -> DuesPage("₹1", owing.size.toLong(), owing.drop(skip.toInt()).take(40)) }

    @Test
    fun readingAgainKeepsAsManyCustomersAsWereShown() = runBlocking {
        val all = (1..95).map(::row)
        assertEquals(all.take(40), duesDownTo(0, shop(all)).rows)
        assertEquals("a reminder to the 60th comes back to the 60th", all.take(80), duesDownTo(80, shop(all)).rows)
        assertEquals(all, duesDownTo(81, shop(all)).rows)
        assertEquals(all, duesDownTo(500, shop(all)).rows)
        assertEquals(emptyList<DueRow>(), duesDownTo(40, shop(emptyList())).rows)
    }

    @Test
    fun nobodyIsMissedWhenSomeonePaysBeforeShowMore() = runBlocking {
        val all = (1..95).map(::row)
        val shown = duesDownTo(0, shop(all)).rows
        val left = all.filter { it.key != "5" }
        assertEquals(left.take(80), duesDownTo(shown.size + 1, shop(left)).rows)
    }
}
