package localretail.phone

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import localretail.core.Garment
import localretail.core.Person
import localretail.phone.ui.ActionButton
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.Figures
import localretail.phone.ui.IconTile
import localretail.phone.ui.Loading
import localretail.phone.ui.Message
import localretail.phone.ui.Monogram
import localretail.phone.ui.PageTitle
import localretail.phone.ui.Piece
import localretail.phone.ui.SearchBox
import localretail.phone.ui.colours

/** Measuring, one question to a page: who, which garment, the numbers. */
@Composable
internal fun MeasurePage(model: LinkModel, m: Measuring, step: Measuring.Step, saved: () -> Unit) {
    var leaving by remember { mutableStateOf(false) }
    val close = { model.drafts.measure = null }
    val back = {
        when (step) {
            Measuring.Step.New -> m.step = Measuring.Step.Who
            Measuring.Step.Garment -> { m.person = null; m.step = Measuring.Step.Who }
            Measuring.Step.Numbers -> if (m.dirty) leaving = true else if (m.order.isEmpty()) m.step = Measuring.Step.Garment else close()
            else -> close()
        }
    }
    BackHandler(onBack = back)
    when (step) {
        Measuring.Step.Who -> Who(model, m, back)
        Measuring.Step.New -> NewCustomer(model, m, back)
        Measuring.Step.Garment -> WhichGarment(model, m, back)
        Measuring.Step.Numbers -> Numbers(model, m, back) { saved(); if (m.order.isEmpty()) m.step = Measuring.Step.Saved else close() }
        Measuring.Step.Saved -> AllSaved(m, close)
    }
    if (leaving) Discard({ leaving = false }) {
        leaving = false
        if (m.order.isEmpty()) m.step = Measuring.Step.Garment else close()
    }
}

@Composable
private fun Discard(keep: () -> Unit, discard: () -> Unit) {
    AlertDialog(
        onDismissRequest = keep, containerColor = colours.surfaceRaised,
        title = { Text("Discard changes?") },
        confirmButton = { TextButton(onClick = discard) { Text("Discard", color = colours.danger) } },
        dismissButton = { TextButton(onClick = keep) { Text("Keep") } },
    )
}

@Composable
private fun Problem(text: String) {
    if (text.isNotEmpty()) Text(
        text, color = colours.danger, textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp).semantics { liveRegion = LiveRegionMode.Polite },
    )
}

@Composable
private fun Who(model: LinkModel, m: Measuring, back: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    var answer by remember { mutableStateOf<Answer<List<Person>>?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(m.search, retry) {
        if (m.search.isNotEmpty()) delay(300)
        answer = model.ask { people(m.search.trim()) }
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = "Customer" }) {
        PageTitle("Customer", back, R.drawable.ic_arrow_left)
        SearchBox(m.search, "Name or mobile", R.drawable.ic_search, R.drawable.ic_x, Modifier.padding(start = 16.dp, end = 16.dp, bottom = 12.dp)) { m.search = it }
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            when (val a = answer) {
                null -> item { Loading() }
                is Answer.Here -> {
                    if (a.value.isEmpty() && m.search.isNotBlank()) item { Message(R.drawable.ic_search, "Nobody found") }
                    itemsIndexed(a.value, key = { _, p -> p.key }) { i, p ->
                        Piece(i == 0, i == a.value.lastIndex, onClick = { m.person = p; m.step = Measuring.Step.Garment }) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                Monogram(p.name, 44.dp)
                                Text(p.name, Modifier.weight(1f), style = type.titleMedium)
                                if (p.ending.isNotEmpty()) Text("··${p.ending}", style = type.bodyMedium.merge(Figures), color = c.textSecondary)
                            }
                        }
                    }
                }
                else -> item { Message(R.drawable.ic_unplug, "Couldn’t load customers", "Retry") { answer = null; retry++ } }
            }
        }
        ActionButton(
            {
                // What was looked for is most of a new customer already.
                val typed = m.search.trim()
                if (typed.any { it.isLetter() }) m.name = typed else if (typed.isNotEmpty()) m.mobile = typed
                m.step = Measuring.Step.New
            },
            c.accentSoft, c.accent, Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp), icon = R.drawable.ic_plus,
        ) { Text("New customer") }
    }
}

@Composable
private fun NewCustomer(model: LinkModel, m: Measuring, back: () -> Unit) {
    val c = colours
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf("") }
    val number = tenDigits(m.mobile)
    val ready = m.name.isNotBlank() && number != null && !busy
    val next = {
        focus.clearFocus()
        busy = true
        problem = ""
        scope.launch {
            // The shop may have this mobile already: then it is that customer, not a second one.
            when (val a = model.ask { people(number.orEmpty()) }) {
                is Answer.Here -> {
                    m.mobile = number.orEmpty()
                    m.person = a.value.firstOrNull()
                    m.step = Measuring.Step.Garment
                }
                else -> problem = "Couldn’t reach the PC · Try again"
            }
            busy = false
        }
        Unit
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = "New customer" }) {
        PageTitle("New customer", back, R.drawable.ic_arrow_left)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            WordBox("Mobile", m.mobile, { m.mobile = it.take(16) }, KeyboardOptions(keyboardType = KeyboardType.Phone, imeAction = ImeAction.Next), KeyboardActions.Default)
            WordBox(
                "Name", m.name, { m.name = it.take(60) },
                KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done), KeyboardActions(onDone = { if (ready) next() else focus.clearFocus() }),
            )
        }
        Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp)) {
            Problem(problem)
            ActionButton(next, c.accent, c.onAccent, Modifier.fillMaxWidth(), enabled = ready) { Text(if (busy) "Checking…" else "Next") }
        }
    }
}

/** A box for words, with its name inside it until something is typed and, where one is [named], above it after. */
@Composable
private fun WordBox(
    label: String, value: String, change: (String) -> Unit, options: KeyboardOptions, actions: KeyboardActions,
    modifier: Modifier = Modifier, named: Boolean = true, ends: @Composable () -> Unit = {},
) {
    val c = colours
    val style = MaterialTheme.typography.titleMedium.copy(color = c.textPrimary)
    BasicTextField(
        value, change, modifier.fillMaxWidth().semantics { contentDescription = label },
        textStyle = style, singleLine = true, cursorBrush = SolidColor(c.accent), keyboardOptions = options, keyboardActions = actions,
    ) { field ->
        Row(
            Modifier.background(c.surface, RoundedCornerShape(20.dp)).heightIn(min = 64.dp).padding(start = 18.dp, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                if (named && value.isNotEmpty()) Text(label, style = MaterialTheme.typography.bodySmall, color = c.textSecondary, modifier = Modifier.clearAndSetSemantics {})
                Box {
                    if (value.isEmpty()) Text(label, style = style, color = c.textMuted, modifier = Modifier.clearAndSetSemantics {})
                    field()
                }
            }
            ends()
        }
    }
}

@Composable
private fun WhichGarment(model: LinkModel, m: Measuring, back: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    var answer by remember { mutableStateOf<Answer<List<Garment>>?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(retry) { answer = model.ask { garments(m.person?.key.orEmpty()) } }
    Column(Modifier.fillMaxSize().semantics { paneTitle = m.who }) {
        PageTitle(m.who, back, R.drawable.ic_arrow_left)
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            when (val a = answer) {
                null -> item { Loading() }
                is Answer.Here -> itemsIndexed(a.value, key = { _, g -> g.key }) { i, g ->
                    Piece(i == 0, i == a.value.lastIndex, onClick = { m.choose(g) }) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Monogram(g.name, 44.dp)
                            Text(g.name, Modifier.weight(1f), style = type.titleMedium)
                            if (g.lastDay.isNotEmpty()) Text(g.lastDay, style = type.bodySmall.merge(Figures), color = c.textSecondary)
                        }
                    }
                }
                else -> item { Message(R.drawable.ic_unplug, "Couldn’t load garments", "Retry") { answer = null; retry++ } }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Numbers(model: LinkModel, m: Measuring, back: () -> Unit, saved: () -> Unit) {
    val garment = m.garment ?: return
    val c = colours
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    val points = garment.points
    val boxes = remember(points) { points.map { FocusRequester() } }
    var at by remember(points) { mutableIntStateOf(-1) }
    var letters by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf("") }
    LaunchedEffect(boxes) { if (boxes.isNotEmpty() && points.all { m.typed[it]?.text.isNullOrEmpty() }) boxes[0].requestFocus() }
    Column(Modifier.fillMaxSize().semantics { paneTitle = garment.name }) {
        // Sideways, the keyboard leaves room for the number and little else.
        val cramped = WindowInsets.isImeVisible && LocalConfiguration.current.screenHeightDp < 480
        if (!cramped) PageTitle(garment.name, back, R.drawable.ic_arrow_left) {
            if (m.order.isEmpty()) ActionIcon({ focus.clearFocus(); model.drafts.points = GarmentDraft(garment, false) }, R.drawable.ic_pencil, "Change what is measured", c.surface, c.textPrimary)
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            Heading(listOf(m.who, garment.lastDay).filter { it.isNotEmpty() }.joinToString(" · "))
            if (points.isEmpty()) Message(R.drawable.ic_ruler, "Nothing to measure")
            points.forEachIndexed { i, point ->
                key(point) {
                    NumberPiece(
                        point, m.typed[point] ?: TextFieldValue(), garment.lastOf(point), i == 0, i == points.lastIndex, letters, boxes[i],
                        focused = { if (it) at = i else if (at == i) at = -1 },
                        next = { if (i < points.lastIndex) boxes[i + 1].requestFocus() else focus.clearFocus() },
                    ) { m.typed[point] = it; problem = "" }
                }
            }
        }
        if (WindowInsets.isImeVisible && at >= 0) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for ((sign, said) in listOf('¼' to "Quarter", '½' to "Half", '¾' to "Three quarters")) {
                    ActionButton(
                        {
                            points.getOrNull(at)?.let { point ->
                                val text = withFraction(m.typed[point]?.text.orEmpty(), sign)
                                m.typed[point] = TextFieldValue(text, TextRange(text.length))
                                problem = ""
                            }
                        },
                        c.accentSoft, c.accent, Modifier.weight(1f).semantics { contentDescription = said }, height = 48.dp,
                    ) { Text(sign.toString(), style = MaterialTheme.typography.headlineSmall, softWrap = false) }
                }
                ActionButton({ letters = !letters }, c.surface, c.textPrimary, Modifier.weight(1.2f).semantics { contentDescription = if (letters) "Numbers" else "Letters" }, height = 48.dp) {
                    Text(if (letters) "123" else "ABC", maxLines = 1, softWrap = false)
                }
            }
        } else {
            Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp)) {
                Problem(problem)
                val changed = problem == CHANGED
                ActionButton(
                    {
                        busy = true
                        scope.launch {
                            if (changed) problem = if (model.readAgain(m)) "" else "Couldn’t load it · Try again"
                            else {
                                val why = model.save(m)
                                if (why == null) saved() else problem = why
                            }
                            busy = false
                        }
                    },
                    c.accent, c.onAccent, Modifier.fillMaxWidth(), icon = if (changed) R.drawable.ic_refresh_cw else R.drawable.ic_check, enabled = !busy && m.taken.isNotEmpty(),
                ) { Text(if (changed) "Load the new ones" else if (busy) "Saving…" else "Save") }
            }
        }
    }
}

/** A point and its number, large; the last one stays in sight once it is changed. */
@Composable
private fun NumberPiece(
    point: String, value: TextFieldValue, last: String, first: Boolean, bottom: Boolean, letters: Boolean, box: FocusRequester,
    focused: (Boolean) -> Unit, next: () -> Unit, change: (TextFieldValue) -> Unit,
) {
    val c = colours
    val type = MaterialTheme.typography
    var here by remember { mutableStateOf(false) }
    val large = LocalDensity.current.fontScale > 1.3f
    Piece(first, bottom, Modifier.clickable(onClickLabel = "Type") { box.requestFocus() }) {
        SideBySide({ modifier ->
            Column(modifier.clearAndSetSemantics {}) {
                Text(point, style = type.titleMedium)
                if (last.isNotEmpty() && value.text.trim() != last) Text("was $last", style = type.bodySmall.merge(Figures), color = c.textSecondary)
            }
        }) {
            BasicTextField(
                value, { if (it.text.length <= 40) change(it) },
                Modifier.widthIn(min = 112.dp, max = if (large) 280.dp else 160.dp).focusRequester(box).onFocusChanged {
                    // Typing over a filled-in number replaces it.
                    if (it.isFocused && !here) change(value.copy(selection = TextRange(0, value.text.length)))
                    if (it.isFocused != here) focused(it.isFocused)
                    here = it.isFocused
                }.semantics { contentDescription = point },
                textStyle = type.headlineSmall.merge(Figures).copy(color = c.textPrimary, textAlign = TextAlign.Center),
                singleLine = true, cursorBrush = SolidColor(c.accent),
                keyboardOptions = KeyboardOptions(keyboardType = if (letters) KeyboardType.Text else KeyboardType.Decimal, imeAction = if (bottom) ImeAction.Done else ImeAction.Next, autoCorrectEnabled = false),
                keyboardActions = KeyboardActions(onNext = { next() }, onDone = { next() }),
            ) { field ->
                Box(
                    Modifier.background(if (here) c.accentSoft else c.surfaceSunken, RoundedCornerShape(16.dp)).heightIn(min = 52.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    field()
                    // The first tap only opens the box. Reaching the text, it would put the cursor inside the old number.
                    if (!here) Box(Modifier.matchParentSize().pointerInput(Unit) { detectTapGestures { box.requestFocus() } })
                }
            }
        }
    }
}

@Composable
private fun AllSaved(m: Measuring, close: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    Column(Modifier.fillMaxSize().semantics { paneTitle = "Saved" }) {
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
        ) {
            IconTile(R.drawable.ic_check, c.successSoft, c.success)
            Text("Saved", style = type.headlineMedium, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            Text("${m.who} · ${m.garment?.name.orEmpty()}", style = type.bodyLarge, color = c.textSecondary, textAlign = TextAlign.Center)
        }
        Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            ActionButton({ m.step = Measuring.Step.Garment }, c.accentSoft, c.accent, Modifier.fillMaxWidth(), icon = R.drawable.ic_plus) { Text("Another garment") }
            ActionButton(close, c.accent, c.onAccent, Modifier.fillMaxWidth()) { Text("Done") }
        }
    }
}

/** A garment's name and its points: type over one to rename it, move it up, or take it off. */
@Composable
internal fun PointsPage(model: LinkModel, d: GarmentDraft, saved: () -> Unit) {
    val c = colours
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    var busy by remember(d) { mutableStateOf(false) }
    var problem by remember(d) { mutableStateOf("") }
    var leaving by remember(d) { mutableStateOf(false) }
    var removing by remember(d) { mutableStateOf(false) }
    var added by remember(d) { mutableStateOf<GarmentDraft.Row?>(null) }
    val close = { model.drafts.points = null }
    val back = { if (d.dirty) leaving = true else close() }
    val run: (suspend () -> String?) -> Unit = { work ->
        focus.clearFocus()
        busy = true
        problem = ""
        scope.launch {
            val why = work()
            busy = false
            if (why == null) { saved(); close() } else problem = why
        }
    }
    val words = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done)
    val done = KeyboardActions(onDone = { focus.clearFocus() })
    BackHandler(onBack = back)
    Column(Modifier.fillMaxSize().semantics { paneTitle = d.shown?.name ?: "New garment" }) {
        PageTitle(d.shown?.name ?: "New garment", back, R.drawable.ic_arrow_left) {
            if (d.canRemove) ActionIcon({ removing = true }, R.drawable.ic_trash, "Remove garment", c.surface, c.danger, enabled = !busy)
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            WordBox("Garment", d.name, { d.name = it.take(40); problem = "" }, words, done)
            Heading("What you measure")
            d.rows.forEachIndexed { i, row ->
                key(row.id) {
                    val box = remember { FocusRequester() }
                    LaunchedEffect(added) { if (added === row) { box.requestFocus(); added = null } }
                    // A comma parts the names where the PC keeps them.
                    WordBox("Name", row.name, { row.name = it.replace(",", "").take(40); problem = "" }, words, done, Modifier.focusRequester(box), named = false) {
                        ActionIcon({ d.up(row) }, R.drawable.ic_arrow_up, "Move ${row.name} up", c.surface, c.textSecondary, enabled = i > 0)
                        ActionIcon({ d.rows.remove(row) }, R.drawable.ic_x, "Take off ${row.name}", c.surface, c.danger)
                    }
                }
            }
            ActionButton({ added = d.add() }, c.accentSoft, c.accent, Modifier.fillMaxWidth(), icon = R.drawable.ic_plus, height = 52.dp) { Text("Add") }
        }
        Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp)) {
            Problem(problem)
            ActionButton({ run { model.save(d) } }, c.accent, c.onAccent, Modifier.fillMaxWidth(), icon = R.drawable.ic_check, enabled = !busy && d.dirty && d.name.isNotBlank()) {
                Text(if (busy) "Saving…" else "Save")
            }
        }
    }
    if (leaving) Discard({ leaving = false }) { leaving = false; close() }
    if (removing) AlertDialog(
        onDismissRequest = { removing = false }, containerColor = c.surfaceRaised,
        title = { Text("Remove ${d.shown?.name}?") },
        text = { Text("Old orders keep it.") },
        confirmButton = { TextButton(onClick = { removing = false; d.shown?.let { g -> run { model.remove(g) } } }) { Text("Remove", color = c.danger) } },
        dismissButton = { TextButton(onClick = { removing = false }) { Text("Cancel") } },
    )
}
