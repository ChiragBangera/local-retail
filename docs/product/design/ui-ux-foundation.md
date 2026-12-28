# UI/UX Foundation

| Field | Value |
| --- | --- |
| Status | Binding product design specification |
| Version | 0.43 |
| Owner | Product manager |
| Parent PRD | Billing, Inventory, and Accounting Software PRD |
| Research basis | [Operational UI/UX Design Systems Review, 2026](../research/ui-ux-systems-2026.md) |
| Primary target | OS-agnostic native Rust + Slint desktop for Windows, macOS, and Linux |
| Companion | The owner's Android phone app, Kotlin + Jetpack Compose on a shared Rust core (§18) |
| Development host | macOS |
| First shop certification | Windows 11 with keyboard, scanner, mouse, A4, and thermal printers |

## 1. Design promise

The application must feel like a dependable shop instrument: calm, specific,
quick, and understandable. It should respect the seriousness of the business
without looking old, intimidating, or generic.

The parents should be able to answer these questions on every screen:

1. Where am I?
2. What can I do here?
3. What is the most likely next action?
4. What will change if I continue?
5. Did the action work?
6. How do I fix or go back from a mistake?

Visual polish is required, but polish means alignment, hierarchy, typography,
states, language, performance, and detail. Decoration cannot compensate for a
confusing workflow.

## 2. Non-negotiable principles

### 2.1 Work before decoration

- The first viewport is the working product, never a marketing page.
- Every visible element supports orientation, input, comparison, decision,
  feedback, or recovery.
- A screen should become simpler when a decorative element is removed; if it
  becomes clearer, the element stays removed.
- The visual design follows the workflow and data hierarchy, not a template.

### 2.2 Natural on every supported OS

- Keep one recognizable product structure and identity across Windows, macOS,
  and Linux while adapting menus, shortcuts, window behavior, fonts, printing,
  file dialogs, focus, and system preferences to each OS.
- Use the product light theme on every supported OS while respecting system
  high-contrast/forced-color, scaling, text-size, and reduced-motion preferences
  through the platform service (Slint does not apply OS contrast themes
  automatically, so the product supplies its own high-contrast token set).
- Do not imitate a mobile app enlarged onto a desktop.
- Browser-like behavior is acceptable only when it matches desktop expectations.
- Do not make macOS or Linux look and behave like Windows, or make Windows look
  like a macOS port.

### 2.3 Recognition instead of memory

- Show product, customer, vendor, invoice, and status context throughout a task.
- Do not require a user to remember a code from another screen.
- Recent and likely choices can be suggested, but the source and selection remain
  visible.
- Dates are shown as dates, not `7 days remaining` alone.
- Consequences are calculated by the software and shown before posting.

### 2.4 One clear next step

- Each task step has one visually dominant primary action.
- Secondary actions remain visible but quieter.
- Destructive, irreversible, financial, and owner-only actions are visually and
  verbally distinct.
- A busy toolbar is not a substitute for deciding what matters.

### 2.5 Density follows the job

- Billing, products, stock, invoices, and reports need compact, stable rows for
  scanning and comparison.
- Onboarding, first printer setup, restore, and corrections need more space and
  progressive guidance.
- Dense regions have visual rest around them; the entire page is not dense.
- Large empty areas and oversized controls must not push ordinary work below the
  fold.

### 2.6 State is never ambiguous

- Draft, Posted, Finalized, Paid, Part-paid, Due, Cancelled, Returned, and
  Quarantined always appear as words.
- Color and icons reinforce state but never carry it alone.
- Saving, posting, printing, backup, and external settlement have separate
  progress and completion states.
- A success message says what changed and the next useful action.

### 2.7 Prevent, preserve, recover

- Prevent impossible and inconsistent input before posting.
- Preserve drafts through navigation, unknown-barcode resolution, and ordinary
  application interruption.
- Show errors beside the field or event that needs correction.
- Use specific confirmations for consequential actions.
- Posted records are corrected through linked workflows; UI never suggests that
  history can be silently deleted.

### 2.8 Accessibility is product quality

- WCAG 2.2 AA is the baseline, not a final aspiration.
- Core flows receive additional cognitive-accessibility treatment for older and
  non-technical users.
- Keyboard-only completion, visible focus, screen-reader semantics, scaling,
  contrast, and reduced motion are release requirements.
- No important information or action is available only by hover, gesture, color,
  sound, or animation.

### 2.9 Real user evidence wins

- The product manager approves workflows, visual direction, and language.
- Parent/cashier observation can overrule a fashionable pattern.
- A screen is not approved because it looks polished in one screenshot.
- Repeated hesitation, misclicks, wrong assumptions, or requests for help are
  design defects to investigate.

## 3. Technical design-system foundation

### 3.1 Component base

Use Slint (`.slint` markup, Rust backend) as the UI toolkit. Build product-owned
components on Slint's basic elements and use Slint's stock widget styles
(Fluent, Cupertino, Material) only inside wrappers. That way no single OS's
look becomes the product's skin. Every interactive component sets
`accessible-role`, `accessible-label`, and related properties, and is reachable
by keyboard. A Phase 0 proof on all supported OSes covers: scan-to-cart speed,
the editable cart table, focus order, NVDA/Narrator/VoiceOver/Orca output,
scaling, the high-contrast token set, Devanagari text, and testability.

The application owns:

- semantic design tokens;
- domain components;
- screen layouts;
- content and terminology;
- density decisions;
- validation and feedback patterns; and
- accessibility acceptance.

Third-party primitives must not be imported directly across feature screens.
Product-owned wrappers stabilize behavior and permit later replacement without
redesigning the application.

Fluent, Apple HIG, GNOME, Shopify, SAP, Carbon, and GOV.UK remain design research
inputs. None of their visual component libraries defines the product's skin.

### 3.2 Platform adaptation boundary

Keep OS variation behind explicit platform services/tokens rather than scattered
`process.platform` checks in feature components.

Daily development, component work, and initial app runs happen on macOS.
Passing on the development Mac does not establish Windows or Linux correctness;
target-OS CI/packaging plus VM and real-hardware checks remain required.

| Concern | Windows | macOS | Linux |
| --- | --- | --- | --- |
| Font | System UI, normally Segoe UI Variable | System UI, normally San Francisco | Distribution/system UI font |
| Primary modifier | Ctrl | Command | Ctrl |
| App menu | Native menu/roles | Native global app menu/roles | Native menu/roles where desktop supports it |
| Window chrome | Standard Windows behavior | Preserve traffic-light/title-bar conventions | Respect window manager conventions |
| Theme | Product light plus system forced colors | Product light plus accessibility preferences | Product light plus system high contrast where exposed |
| Files/printing | Native dialogs and installed printers | Native dialogs and installed printers | Native dialogs and CUPS/installed printers |

Product invariants such as information architecture, language, document state,
money/stock consequences, semantic color purpose, spacing rhythm, and domain
components remain consistent across OSes.

### 3.3 Domain component examples

- `ProductScannerSearch`
- `VariantMatrix`
- `BillLine`
- `QuantityStepper`
- `MoneySummary`
- `MarginGuidance`
- `DocumentStatusHeader`
- `StockMovementTimeline`
- `ReturnEligibilityLine`
- `ConsequencePreview`
- `PaymentComposer`
- `PrinterProfilePreview`
- `BackupHealth`

Components must have documented default, hover, focus, active, selected,
disabled, loading, error, empty, and permission-denied states where applicable.

### 3.4 Tokens, not magic values

Feature `.slint` files use semantic tokens from exported globals, such as
`Color.text-primary`, `Color.surface-raised`, `Space.s3`, and
`Size.control-default`, rather than arbitrary hex codes and pixels.

Global tokens hold raw values. Semantic tokens describe purpose. Component
tokens are added only when a real component need cannot be expressed by semantic
tokens. The light theme and high-contrast/forced-color modes share semantic names.

## 4. Information architecture

### 4.1 Application shell

Use a stable left navigation rail on owner/accountant screens and a simplified
counter shell for cashier billing.

Initial owner navigation groups:

| Group | Destinations |
| --- | --- |
| Sell | New bill, Held bills, Returns & exchanges, Dues (owner: who owes, and their reminders), Offers (owner: sales, combos, price lists) |
| Stock | Products, Add stock, Stock movements |
| Relationships | Customers, Vendors |
| Money | Money received, Money to pay, Expenses |
| Understand | Reports, Accounting, GST |
| Tools | Barcode generator (labels for anything outside the stock; owner and staff allowed to print tags) |
| System | Backup, Users, Settings |

Rules:

- `New bill` remains immediately available.
- `Backup` shows a small status indicator when stale or failed, not a constant
  alarm when healthy.
- `Settings` is pinned at the bottom and does not contain ordinary daily tasks.
- Role permissions hide irrelevant destinations and explain disabled actions
  when context matters.
- Use “Owner approval required” for cashier discount exceptions. Keep the
  reason and item-specific price guidance on owner screens.
- Navigation depth is normally two levels and never exceeds three without a
  product review.
- Back returns to the previous meaningful location and preserves list/search
  context.
- The rail is dark (`nav` #1B2330) and the work area stays light (2026-12-03, the
  user): the rail recedes, so the page is what the eye lands on. Words on the rail
  are light (`nav-text`), group names and icons softer (`nav-muted`), the open page
  is a lighter indigo band with a bright mark (`nav-active`, `nav-accent`). High
  contrast keeps a white rail with black words.
- On short windows, More sections reveals the remaining destinations. Keyboard
  focus scrolls the destination into view. Backup and Settings stay pinned. The rail stops
  on a whole destination, never half of one.
- A number beside a destination counts what is to be done there today: on Dues, the
  customers due a reminder.

### 4.2 Persistent context

The shell may show:

- current company;
- current user/role;
- current financial year when relevant;
- offline/local status only when useful;
- backup attention state; and
- owner-PIN authorization state while active.

Do not turn the title bar into a strip of badges. Healthy background conditions
stay quiet.

### 4.3 Home

Home is an operational launch and attention surface, not a card gallery.
The app opens on New bill after signing in, not on Home, so the counter can scan
at once; a role that makes no bills opens on Home. A warning that stops billing
(a wrong computer date) is shown on New bill itself.

- Primary actions appear as a compact command area.
- No takings, dues, or other money totals: the screen faces the counter, where
  customers can read it. Today's sales, cash, and UPI are on Money; what
  customers and vendors owe, on their own pages. A worklist item names no shop
  total; its button opens the figure. Dues to remind (Dues) and the other reminders
  (Customers → Reminders today) are two items, each with its own number and button.
- Exceptions such as failed backup, negative stock, unpaid dues, or purchase
  drafts form one prioritized worklist.
- Charts appear only when a trend changes a decision.
- No greeting hero, motivational copy, stock illustration, or oversized title.

## 5. Reusable screen archetypes

### 5.1 Guided task

Use for onboarding, restore, first printer setup, opening balances, imports, and
other unfamiliar or risky work.

- Visible step name and progress.
- One conceptual decision per step.
- Back, Save and exit where valid, and one primary Continue/Post action.
- A final review summarizes concrete consequences.
- Data survives Back and ordinary interruption.

### 5.2 Workbench

Use for counter billing and vendor purchase entry.

- Stable multi-region layout with search/scan, line work, and totals/actions.
- Keyboard and scanner focus are deliberate.
- Dynamic content does not move primary actions.
- Posting and payment remain visible without covering the lines being reviewed.

### 5.3 Collection/worklist

Use for products, vendors, customers, invoices, purchase bills, returns, and
stock exceptions.

- Page title, primary create action, search, saved/common views, and table.
- Sensible default sort and period.
- Row identity is first; status and next action are scannable.
- Selection enables a contextual action bar.
- Advanced filters remain available without blocking ordinary access.
- The lists of one page never repeat each other under another name. Each holds one
  thing, its count is in its name when something waits in it, and money owed is called
  money, or on a bill "Left to pay", never "dues" next to "due today". A list with dates has the When row of §5.6,
  goes by one day that its column shows, and is in that day's order. A search looks
  through every list at once.

### 5.4 List/detail

Use when people repeatedly inspect a list and one record, such as held bills,
customer dues, or vendor claims.

- List and selected detail retain stable proportions.
- Selection never looks like navigation to an unrelated page.
- At narrow widths, detail becomes a full page with clear Back behavior.
- **Dues** (owner) is who owes. The total still to come and the number of customers are
  under the title, the same figures as on the phone (§18.23) and Customers. The list has
  the longest unpaid first: name, "Reminded 12 Dec", amount, and days, in the warning
  colour once they have waited as long as the owner allows. Nobody leaves it until they
  have paid. Stitching money is not in it.
- The customer chosen shows what is left to pay, Collect money for all of it, each unpaid
  bill ("₹500 of ₹2,000"; a row opens the bill window, with its own Collect), old dues,
  and the message, which can be changed before Send on WhatsApp. Then Sent or Called with
  a note. Without a mobile, or for someone who asked for no messages, only Called. It says
  "Already reminded today" before another goes out.
- The first in the list is chosen when Dues opens. ↓ and ↑ go along the list from the search;
  Enter goes to WhatsApp, then the note, then Sent. A search that leaves out the one chosen
  chooses the first found, or nobody, so a reminder never goes to someone not on the list;
  while a note or message is being typed, or WhatsApp was opened, they stay. What is being
  typed stays when the phone records a reminder meanwhile; a message is written again only
  when what they owe has changed. The one chosen has a bar at its left edge as well as the
  tint, and is in view when Dues is opened again. After Sent, Called, or Collect money the
  keyboard is back in the search.
- Customers → Reminders today has the rest: stitching, birthdays, anniversaries, and
  offers. Both open the same Messages and days.

### 5.5 Object page

Use for one product, vendor, customer, sale, purchase, return, or journal.

- Identity, document number, date, amount, and status remain visible.
- Where money is still to be collected, that amount is the largest figure on the page
  and in the window that takes it (§7.1, amount to collect), beside the total and every
  payment with its day and how it was paid. The printed copies carry the same figures.
- A bill that had money left to pay shows Paid, a large **Left to pay**, and one button
  with the amount, "Collect ₹500", which takes money for that bill. Collecting money is
  one window everywhere (`CollectWindow`). The bill's copies print the box a stitching
  slip has: total, each payment with its day, and LEFT TO PAY or PAID IN FULL (NOTHING
  LEFT when goods brought back cleared it). Bills paid at once look and print as before.
- **Change customer** stands beside the name on a bill and on a stitching order, and stays
  when the bill itself can no longer be edited. One window everywhere
  (`ChangeCustomerWindow`): Correct the name or mobile, It was someone else, or Walk-in
  customer. It says in one line what goes with the change ("₹500 left to pay goes with
  it"), needs the owner or their PIN, and offers to print again. When money stops it, it
  says which and what to do first.
- **Edit order** opens the order in the form it was booked with, filled in, until it is
  handed over; after that the button is Edit measurements, and what can no longer change is
  shown as words, not greyed boxes. The customer and the money have their own buttons.
- Related sections use tabs or anchored headings based on depth.
- Actions live in one consistent header/command location.
- Audit, accounting, and technical details use progressive disclosure.
- Cards are used only for genuinely separable repeated items, not every section.

### 5.6 Report

Use for prebuilt operational, financial, GST, stock, and discount reports.

- Opens with a useful default period and no mandatory filter form.
- Period presets are visible, and so are the period's own days: From and to
  stay on screen beside the preset, filled in, and typing or picking a day
  switches the preset to chosen dates. Never hide date entry inside a menu item.
- Top to bottom: report tabs (daily reports first), the When row, a Show row
  with the report's own views and Group by, chips only while details are kept,
  then the headline figures or summary line, then the table.
- Headline figures (`KpiBand`): three to five figures in one bordered band, not
  separate cards; each a label, a large value scaled with `Theme.scale`, and a
  short note; equal widths; a figure needing a look carries the warning icon
  and colour together, never colour alone; one figure may carry a small link
  (Change budget). The first figure's note compares with the days before. The
  band's figures print above the table, and "What do these numbers mean?"
  defines each one.
- Summary, exceptions, detail table, and definitions follow a stable order.
- Print, Save PDF, and Export data are predictable commands.
- Reserve margins and safe prices for owners. Omit restricted fields from
  headings, cells, summaries, accessible labels, help and exports. Use the
  accountant view for the year-end pack.
- A chart must answer a named question and expose underlying values.

### 5.7 Settings

Use a two-region layout: settings navigation on the left and a readable detail
column on the right.

- Group by user intent: Company, Billing, GST, Products & stock, Printing,
  Users & permissions, Backup & data, Accounting, Appearance & language.
  Built 2026-11-21 as: Shop and people, Printers, Bank accounts and UPI,
  Selling and returns, GST rates, Starting out (owner), Easier to see; one
  section shows at a time. Offers (sales, combos, price lists) are daily work
  and live under Sell, not in Settings. The owner's stitching jobs and
  measurements live in Tailoring, where they are used, and can be changed from
  a new order without losing what is typed.
- Ordinary settings use sections and aligned fields, not floating cards.
- Binary settings use switches/checkboxes; option sets use radio groups,
  segmented controls, or selects according to count and importance.
- Changes with broad consequences show scope and effective date.
- Printer and backup settings include direct Test/Verify actions.
- Search settings only after the number of settings justifies it.

## 6. Anchor experiences

These three experiences establish the design language before the rest of the UI
is implemented.

### 6.1 Create My Company onboarding

- No full application navigation before minimum setup is complete.
- A restrained step rail or progress header shows location without implying a
  long technical installation.
- Main form width is approximately 640-760 px on desktop; it does not stretch
  fields across a wide monitor.
- Labels are top-aligned and always visible.
- Optional fields are marked `Optional`; required fields are the default.
- Business terms use examples from Indian apparel retail.
- Local data ownership and backup are explained at the moment they matter, not
  in a welcome essay.
- Review shows the company, GST status, financial year, invoice numbering,
  printer default, backup location, and owner identity before creation.
- Creation progress identifies database, company, user, settings, and verified
  backup without exposing implementation jargon.

### 6.2 Counter billing

At a common 1366 x 768 Windows viewport, use three stable regions:

- a compact navigation/utility rail of about 64-72 px or an explicitly collapsed
  counter shell;
- a flexible bill workspace containing scan/search and bill lines; and
- a checkout summary of about 320-360 px.

Behavior:

- Scanner/search receives the initial focus and has a persistent, visible label.
- Successful scan gives visual and optional subtle sound feedback.
- Repeated scan increments quantity without creating duplicate-looking lines.
- The newest/changed line is visibly but briefly emphasized without moving.
- Product name, size, color, quantity, unit price, discount, tax where useful,
  and line total are scannable.
- Quantity uses direct input plus stable decrement/increment icon controls.
- Discount guidance appears only when requested or relevant; it does not turn
  every line into an analytics panel.
- Keep the amount to pay in one accent-tinted band, outlined in high contrast.
  Keep totals and the finish action visible while the cashier reviews the cart.
- Payment is Cash, UPI, Card or Split, with a **Part paid** tick under it. The tick is
  never on by itself: an amount below the total says how much is left and to tick Part
  paid, so a slip of the keyboard never becomes something a customer owes. Ticked, one
  box asks for Paid now (empty is nothing; cash already typed moves into it), or the
  Split boxes stay, and a strip under To pay says **Left to pay** in the warning color.
- Money left to pay needs someone to pay it: Finish asks who, for a name and a mobile
  number. A saved customer without a mobile is still that customer.
- A bill opened for editing with money left has Part paid ticked and Paid now empty. If
  its printed QR was never paid, UPI is chosen and the banner says to take the old bill
  back, with the amount its QR asks for.
  If that QR is paid, or the bill's customer is changed, while it is being edited, the
  edit follows, so finishing never counts that money twice.
- Show F4 beside the customer field. When search results appear, show the keys
  to select, add and clear where the window has room.
- Who the bill is for leads the bill workspace (decided 2026-12-01: the owner's
  father missed a small customer card above the totals): a full-width customer
  bar above the scan box whose first view is the customer's mobile number box
  (mobile-number wide), then "or" and Walk-in customer as a choice button with
  its own tick (CheckChip, not the stock tick box). Typing finds customers; a
  whole mobile nobody has offers their name in the same row to add them. Finish asks who
  the bill is for until a customer is chosen or Walk-in is ticked. The scan box
  keeps the keyboard until the mobile box is clicked or F4 is pressed, and
  digits scanned into the mobile box go on the bill as an item.
- Hold, clear, return, and print are secondary to scan and pay.
- Negative stock, unsafe discount, due, and owner approval state use plain
  explanations at the affected action.
- Keyboard operation never depends on remembering undocumented shortcuts.
  Approved shortcuts appear in menus and tooltips.

### 6.3 Settings and Company

- Stable settings navigation width of approximately 208-240 px.
- Detail content width normally 720-960 px, aligned to one readable start edge.
- Section titles are compact; page title is not hero-sized.
- Company identity appears in the first viewport.
- Save behavior is explicit: immediate save only for low-risk preferences;
  reviewed Save for company, GST, invoice numbering, accounting, user, backup,
  and printer consequences.
- Each printer profile has Preview, Test print, and Verify result actions.
- A setting that changes how paper comes out is tried before it is saved: the test print uses
  what the screen shows. Darkness of price tags (Normal, Dark, Darkest) sits on the row of Line
  up on every sticker and shows only when tags go as label commands, where the app sets it;
  its info icon says what to check when Darkest is still faint.
- A document that may be partly on paper is never sent again by itself. The message says to look
  at the paper before printing it again.
- Small words on price tags are semibold: at their size plain strokes are one printer dot wide
  and come out faint. The code's own line stays plain, so a 0 never reads as an 8.
- Backup shows last successful verification and Restore is visually separated
  from ordinary settings.

## 7. Visual language

### 7.1 Typography

Use each OS's default UI typeface (Segoe UI Variable, San Francisco, or the
distribution font), which Slint picks by default. Bundle Noto Sans Devanagari
(and later regional Noto faces) as a fallback so Indic text renders the same
on every machine.

Initial type roles:

| Role | Size / line height | Weight | Use |
| --- | --- | --- | --- |
| Page title | 24 / 32 px | 600 | Screen identity |
| Section title | 18 / 26 px | 600 | Major section |
| Subsection/title | 16 / 24 px | 600 | Local hierarchy |
| Body | 15 / 22 px | 400 | Default user-facing text |
| Body strong | 15 / 22 px | 600 | Labels and emphasis |
| Table/control | 14 / 20 px | 400 | Dense operational data |
| Caption | 12 / 16 px | 400 | Secondary metadata only |
| Monetary total | 24 / 32 px | 650 | Bill/payment total |
| Amount to collect | 40 / 52 px | 700 | The one amount a customer still has to pay, read across the counter |

Rules:

- No user-facing text below 12 px.
- Ordinary body content does not default to caption styling.
- Sentence case is used throughout.
- All caps is reserved for established codes such as GSTIN, HSN, and SKU.
- Text is left aligned in English; numeric table columns align for comparison.
- Money and quantities use tabular numerals.
- Font size does not scale continuously with viewport width.
- Long translated text wraps; it never overlaps or silently clips critical
  meaning.

### 7.2 Spacing and grid

Use a 4 px base scale:

`0, 2, 4, 8, 12, 16, 20, 24, 32, 40, 48, 64`

- 4-8 px: icon/label and tightly related control internals.
- 12-16 px: fields, rows, and related groups.
- 20-24 px: subsection separation.
- 32-40 px: major page regions.
- 48-64 px: rare, primarily guided tasks or intentional page edges.

Alignment follows stable grid lines. Do not center arbitrary content merely to
fill a large display. Section spacing replaces decorative containers where
possible.

### 7.3 Control dimensions

| Element | Standard | Compact | Notes |
| --- | --- | --- | --- |
| Input/button | 40 px | 36 px | Core touch-prone actions may use 44 px |
| Icon button | 40 x 40 px | 32 x 32 px | Tooltip and accessible name required |
| Table row | 44 px | 36 px | Standard default for parents |
| Navigation row | 40-44 px | Not applicable | Stable hit area |
| Billing line | 48-56 px | 44 px | Accommodates variant and quantity |
| Vendor bill line | Not applicable | 40 px row, 32 px boxes | A deliberate exception, below |

WCAG's 24 x 24 px minimum target is a floor. Primary and repeated shop actions
aim for 40-44 px while data tables may use compact rows with distinct targets.

Vendor bill lines (2026-12-13, from the user: a long bill took too much height for
each line, "it should show everything and be compact enough vertically and
horizontally") are a table typed in from a paper bill, mostly with the keyboard: one
40 px row a line, every box and figure in its own column, with 32 px boxes, below the
compact 36 px on purpose. Text stays at the table sizes (14 px, notes 13 px), the boxes
stay well above the 24 px floor, and Bigger text and Screen size scale the rows with
everything else. Where the item column would be narrower than 200 px (Bigger text, a
larger Screen size, Windows at 125% on a 1366 x 768 screen), the line takes a second
row under the item instead of cutting anything off. Slint was not the limit: the old
height was the screen's own layout (a 60 px row and a 48 px row of tag buttons).

### 7.4 Shape

- Default control radius: 4 px.
- Dialog, popover, and true repeated-item container radius: 6-8 px.
- No radius above 8 px without product review.
- Pills are reserved for compact statuses/tags whose shape aids recognition.
- Page sections are not floating rounded cards.
- Cards are not nested inside cards.
- Borders and surface contrast define structure before shadows.

### 7.5 Color

The light theme (2026-12-03, from the user: the app should look as good as SolidCraft
and its "color science make sense") is one family worked out in OKLCH, a colour space
where equal steps of lightness look equal:

- Neutrals lean faintly toward the accent's blue-indigo hue (262), so greys and blue
  sit together instead of fighting.
- Lightness moves in even steps: canvas, sunken surface, borders, muted, secondary,
  and primary text.
- The meaning colours (success, warning, danger, info) sit at matched lightness, so
  none shouts louder than another, and each has a soft tint for its background.
- `scripts/palette.py` holds every colour as lightness, chroma, and hue, prints the
  hex values, checks every pair the screens use against WCAG, and checks that
  `crates/app/ui/theme.slint` carries the same values. A colour is changed there
  first, never by hand in the theme.

| Purpose | Token | Value | Use |
| --- | --- | --- | --- |
| Canvas | `canvas` | `#EDF0F6` | App background behind the work surfaces |
| Surface | `surface` | `#FFFFFF` | Working surface |
| Sunken surface | `surface-sunken` | `#F2F4F8` | Table headings, read-only boxes |
| Primary text | `text-primary` | `#191E27` | Main content (16.7:1 on white) |
| Secondary text | `text-secondary` | `#4A505B` | Supporting content (8.1:1) |
| Muted text | `text-muted` | `#5C626C` | Hints and notes (6.1:1; 5.4:1 on canvas) |
| Border | `border` | `#D5D9E0` | Dividers and table structure |
| Strong border | `border-strong` | `#8B919B` | Field and control edges (3.2:1) |
| Accent | `accent` | `#385CC1` | Primary action and focus, used sparingly (6.1:1) |
| Success | `success` | `#1D6839` | Posted, paid, verified |
| Warning | `warning` | `#7C500F` | Attention without failure |
| Danger | `danger` | `#B02B27` | Destructive, failed, loss |
| Information | `info` | `#0B6677` | Neutral information |
| Sidebar | `nav` | `#1B2330` | The dark rail (§4.1); its words 13.1:1, group names 7.3:1 |

Rules:

- Text meets at least 4.5:1 contrast; large text and non-text controls meet their
  WCAG requirements. `scripts/palette.py` must report no problems.
- Status uses text plus icon/shape, never color alone.
- Green is not used for every positive number and red is not used for every
  negative accounting number without context.
- Accent is not painted across every surface.
- No gradients in the operational application shell or feature screens.
- Light is the only standard product theme for the initial product and pilot: the
  work area is always light; only the navigation rail is dark. System high-contrast
  and forced-color modes remain supported and tested, with their own hand-set
  colours (pure black on white, white rail).

### 7.6 Iconography

- Use Lucide icons (ISC license, bundled as SVG via `@image-url`) consistently where a matching symbol exists.
- Common icon-only actions such as search, close, increment, decrement, print,
  and overflow have accessible names and tooltips.
- Unfamiliar, consequential, and destructive actions use icon plus text.
- Do not manually draw SVGs for common controls.
- Do not mix emoji, filled icons, outlined icons, and brand icons as decoration.
- Icons are normally 18-20 px inside standard controls and never carry status
  meaning alone.

### 7.7 Elevation and material

- The base application uses flat surfaces, borders, spacing, and hierarchy.
- One restrained shadow level may distinguish menus/popovers.
- A stronger level is reserved for dialogs.
- OS materials may appear only in non-content window chrome after performance,
  contrast, transparency-preference, and cross-platform fallback validation.
- No glass panels, glowing edges, blur-heavy cards, or floating decorative
  surfaces.

### 7.8 Motion

Movement says what changed, never makes anyone wait (2026-12-03, from the user: "work
on animations"). The durations are tokens in `Theme`:

| Token | Time | Used for |
| --- | --- | --- |
| `t-fast` | 120 ms | A colour on hover, focus, press, or tick; a list box opening (fades and drops 4 px) |
| `t-med` | 180 ms | A dialog coming in (the dimming fades, the window rises 12 px); a message sliding up 16 px |
| `t-page` | 160 ms | A page fading in from 55%, so it is readable at once (`PageIn`) |
| `t-flash` | 600 ms | A bill row fading back after its quantity changed |

Rules:

- Ease out, no bounce or spring.
- Scans, totals, saving, and posting are never delayed for animation: what changes
  is drawn at once and only its colour or position settles.
- Nothing moves to decorate. A movement answers something the person did.
- Less movement (Settings → Easier to see) sets every time to 0. The computer's own
  setting does the same: Windows' Animation effects, macOS Reduce motion, and
  GNOME's animations switch are read at start.
- Loading uses a stable skeleton/progress region only when duration warrants it;
  it does not cause layout shift.

## 8. Controls and interaction

### 8.1 Buttons and commands

- One primary button per action region.
- Buttons perform actions; links navigate.
- Switches represent immediate binary settings.
- Checkboxes select one or more independent choices.
- Radio groups or segmented controls expose a small important option set. In a
  line table where the same three-way choice repeats on every line, it is one box
  that says the choice in words, changed with ← → as on the buttons and listed on a
  click, with nothing chosen shown in amber with the warning icon (the vendor bill's
  tags, 2026-12-13: three buttons on each line made it twice as tall and as busy as
  the boxes). What such a choice still needs (their code) is asked in a small window
  and then stands in the box itself: choosing never adds a box under the line or
  moves the lines (2026-12-22).
- A box's frame is drawn over what it holds, so all four edges show at every
  screen size (2026-12-22).
- Select menus handle larger option sets.
- Numeric values use direct input; steppers support repeated small changes.
- More/overflow contains low-frequency related commands, never the only path to
  a critical action.
- Disabled controls explain why when the missing requirement is actionable.

### 8.2 Forms

- Visible top-aligned labels are the default.
- Placeholder text is an example, never the label.
- Helper text appears only when it prevents a likely mistake.
- Units and currency are part of the field, not remembered from a heading.
- Required/optional convention is consistent across the app.
- Validate format after meaningful input or on blur; do not shout on each
  keystroke.
- Posting performs a full validation and focuses the first issue.
- Long forms provide a focusable issue summary plus inline errors.
- Errors use the field's language and state the correction.
- Entered values are preserved after validation errors.

### 8.3 Tables

- Tables remain tables; rows are not converted into desktop cards.
- Identity columns are sticky where horizontal comparison needs it.
- Header and important totals remain visible during long scrolling.
- Default columns answer the ordinary task; optional columns use a column menu.
- Sorting shows the active sort in icon and accessible text.
- Search and common views precede advanced filters.
- Row hover aids scanning, but every action is keyboard/touch discoverable.
- Row selection enables one contextual batch-action area.
- Currency and quantities align consistently and use tabular numerals.
- Empty, loading, error, no-result, partial-data, and no-permission states are
  designed explicitly.
- Pagination/virtualization must preserve selection and focus predictably.

### 8.4 Feedback and messages

- Inline status handles progress that belongs to one object or field.
- A non-blocking notification confirms reversible or background success.
- A persistent banner handles page-wide problems requiring action.
- A dialog is reserved for a blocking choice or serious consequence.
- Never use a generic `Something went wrong` without a recovery action.
- Technical detail may be copied from an expandable diagnostic section, but it
  is not the primary message.
- Success does not require dismissing a modal before continuing ordinary work.

### 8.5 Confirmation and undo

- Prefer drafts, previews, reversible changes, and undo for low-risk actions.
- Confirm only when the consequence is serious or cannot be immediately undone.
- Confirmation names the object and concrete effect on stock, money, GST,
  accounting, backup, or access.
- Primary destructive actions use clear verbs such as `Cancel invoice` or
  `Restore backup`, not `Yes`.
- PIN authorization and confirmation are separate concepts and must not be
  collapsed into an unclear dialog.

### 8.6 Keyboard and scanner

- Every primary flow works with keyboard alone.
- Focus order follows visual/task order and returns sensibly after dialogs.
- Composite controls use expected arrow-key navigation.
- `Enter`, `Space`, `Escape`, and Tab behavior matches desktop and component
  expectations on the active OS.
- A key held down presses a button once (2026-12-22): the repeats the keyboard sends do
  nothing, so a held Enter cannot print a stack of receipts or pass by a saved bill.
- On a bill just saved, Enter prints the receipt and Enter again starts the next bill
  (2026-12-22). The button Enter will press has the ring and the word Enter. A bill
  finished with Print with QR is already printed, so one Enter starts the next.
- Shortcut labels render `Command` on macOS and `Control` on Windows/Linux; a
  central registry owns platform mapping and prevents conflicting duplicates.
- Global shortcuts are registered centrally, avoid OS/browser conflicts, and
  appear in menus/tooltips.
- Scanner input is treated as fast keyboard input but isolated from accidental
  activation of unrelated focused controls.
- Scan success, unknown barcode, quantity increment, and blocked item have
  distinct feedback.
- Shortcuts improve expert speed but are never required knowledge for a parent.
- Data-entry screens move with Enter and the arrow keys (PRD §4.4, 2026-11-29):
  Enter keeps the value and moves to the next box in fill order, and from the
  last box to the main button; ↓/↑ move to the box below/above (the same column
  in a table); ←/→ stay inside the text. Product components take this from the
  screen by name (`Nav`: `nav-name`, `nav-next`, `nav-up`, `nav-down`), never
  by moving Tab order. A list box's own list takes ↓/↑ while it is open.
- Every screen and window moves on with Enter (2026-12-10), with no wiring per
  screen: where no `nav-next` is named, Enter's move (`Nav.next`) is the
  window's own Tab while `Nav.entering` is on, and only boxes, lists of
  choices, segmented choices, and buttons that are a stop (`enter-stop`: the
  primary or danger button, or an outlined button that is a box's own action)
  take the keyboard then. Cancel, side buttons, icon buttons, rows, tick boxes,
  and the menu are passed over (Tab still reaches them). A box reached by Enter
  selects its text. `enter-stays` keeps the keyboard in a box whose Enter does
  its own work (scan, search, PIN). Each step or window starts with the
  keyboard in its first box.
- Text boxes write a capital at the start of each word as typed (PRD §7.1,
  2026-12-10), by default in every product box (`proper`); `caps` for vendors,
  models, sizes, colours, and GSTIN; `proper: false` for search, codes,
  reference numbers, email, UPI ID, folders, and dates. Passwords and PINs are
  never changed, and multi-line messages stay as typed.

### 8.7 Windows on a short screen

- The title, its close button, and the row of buttons always show. What is
  between them scrolls when the screen is too short (`DialogBody`), with a line
  at the edge where more is hidden.
- What a button just answered (an error, a question to confirm, a short result)
  sits by the buttons, outside the part that scrolls.
- A long list gives way first (`vertical-stretch: 1` with a smallest and a
  preferred height), down to about three rows; only then does the middle
  scroll. Never guess a list's height from the window's.
- A row keeps the height of its words: no fixed `min-height` on a row whose text
  wraps, or a short screen squeezes it until lines overlap.
- A window's width follows bigger text (the `Dialog` frame does it). A row of
  ticks or buttons that can be long wraps (`FlexboxLayout`); a sideways scroll
  bar is the last resort, never the plan.

## 9. Content design

### 9.1 Voice

The interface is calm, direct, respectful, and specific. It is not chatty,
corporate, cute, or dramatic.

- Use everyday retail language.
- Use active voice and short present-tense sentences.
- State what happened and what to do next.
- Avoid blame, fake apology, hype, and exclamation marks.
- Do not explain obvious controls in permanent screen text.
- Put rare definitions in contextual help or `Explain` actions.

### 9.2 Preferred terminology

| Prefer | Avoid in ordinary UI |
| --- | --- |
| New bill | Create sales transaction |
| Add stock | Post inward inventory |
| Vendor bill | Purchase voucher entry |
| Money received | Receipt-side cash flow |
| Money to pay | Accounts payable position |
| Save draft | Persist document |
| Finalize bill | Commit transaction |
| Return by 23 July | Eligible for T+7 |
| Owner approval needed | Authorization exception |
| This item will not be available to sell | Inventory disposition: quarantine |

Formal accounting/GST terms remain available in accountant views and printed
documents where required.

### 9.3 Localization

- All visible strings use translation keys from the first implementation.
- Layouts allow approximately 30-40% text expansion.
- Do not concatenate translated fragments.
- Dates, INR, decimals, tax, and units use locale-aware formatting.
- English copy should avoid idioms that translate poorly.
- Regional-language quality requires a human reviewer familiar with retail.

## 10. Accessibility and older-user requirements

### 10.1 Baseline

- WCAG 2.2 AA for the renderer.
- Semantic HTML and correct accessible name, role, value, state, and relation.
- Full primary-flow keyboard completion.
- Visible focus with at least the required contrast and no obscuring sticky UI.
- Text contrast of at least 4.5:1 and non-text contrast of at least 3:1 where
  required.
- No color-only, shape-only, sound-only, or motion-only meaning.
- Zoom/text enlargement without clipped or overlapping content.
- OS high-contrast and reduced-motion behavior.
- Narrator on Windows, VoiceOver on macOS, and an approved Linux screen reader
  plus automated accessibility testing.

### 10.2 Cognitive support

- Stable navigation and action placement.
- Short critical paths with one decision at a time when risk is high.
- No arbitrary timeout for forms or billing drafts.
- Back never discards entered data silently.
- Calculations and policy deadlines are shown, not delegated to the user.
- Concrete examples for unfamiliar business settings.
- Important confirmation includes the object and consequence.
- Help is contextual and does not require leaving the task.
- The UI accepts harmless variations in phone, date, barcode, and money input
  where unambiguous.

### 10.3 Visual comfort

- Default body text is 15 px rather than relying on 12-13 px text.
- Core controls use 40-44 px targets.
- Secondary text remains readable and is not low-contrast grey.
- Dense tables provide a Standard density by default and an optional Compact
  density for experienced users; font size is not reduced below the table role.
- Users can enlarge UI without losing commands or totals.
- Screen size (Settings → Easier to see), one choice for the whole shop: Smallest
  80%, Smaller 90%, Normal 100%, Bigger 110%, Biggest 125%. The whole window is
  drawn at the computer's own display scale times the choice, so text, spacing,
  and fixed widths all follow evenly and nothing is laid out twice. It is for a
  computer whose display scale (Windows' 125% or 150% on a small screen) makes
  every screen feel too big, with too much scrolling. "Bigger text and buttons"
  stays a separate, larger type and target size on top of it. Snapshots check a
  size with `LR_ZOOM=0.8`.
- Critical states never flash.

## 11. Performance is interaction design

- Typing, scanning, selection, quantity, and cart total response should feel
  immediate on target shop hardware.
- Avoid animation, remote fonts, and decorative assets that delay startup.
- Local data appears from SQLite without a fake network skeleton.
- Operations over 300-500 ms provide stable feedback when delay is perceptible.
- Long backup, restore, import, report, and posting work shows real stage/progress
  where measurable and never leaves an ambiguous half-state.
- The renderer must remain responsive while system operations run.

Exact performance budgets will be measured on representative Windows, macOS, and
Linux hardware during Phase 0 and converted into release thresholds. Windows
shop hardware remains the first and strictest counter-speed certification.

## 12. Anti-slop rules

The following require explicit product-manager approval and a demonstrated user
benefit; otherwise they do not ship:

- gradient or illustrated application backgrounds;
- decorative blurred blobs, orbs, glow, noise, or mesh;
- glassmorphism or heavy translucency in working content;
- oversized hero headings in dashboards, settings, reports, or forms;
- a dashboard composed mainly of rounded metric cards;
- cards inside cards or every page section floating as a card;
- excessive 12-24 px corner radii or pill-shaped ordinary buttons;
- monochromatic blue/purple styling across all surfaces;
- generic marketing copy, slogans, or feature explanations in the app shell;
- stock/AI illustrations for normal empty states;
- random icon mixtures or manually drawn common-control SVGs;
- low-contrast grey body text;
- hidden hover-only commands;
- animation that blocks or delays work;
- decorative charts without a named decision or accessible data;
- fake live data, fake customer avatars, fake activity feeds, or invented AI
  insights in production screens;
- responsive layouts that collapse tables into incoherent card feeds;
- center-aligned forms or operational text merely for visual symmetry;
- clever labels that replace familiar retail language; and
- tooltips or instructions used to excuse an inherently unclear control.

This is not an instruction to make the product visually plain. Distinction must
come from exceptional proportions, typography, alignment, domain-aware
components, invoice/product imagery where useful, strong states, and thoughtful
micro-interactions.

## 13. Design and implementation workflow

### 13.1 Before implementation

For each major workflow:

1. Write the user, trigger, goal, inputs, decisions, completion state, and
   recovery path.
2. Draw the flow and identify where data/authorization changes.
3. Produce low-fidelity wireframes for the smallest complete path.
4. Review terminology with the product manager.
5. Test the flow with realistic garment data.
6. Produce one high-fidelity proposal using approved tokens/components.
7. Review default, loading, empty, error, permission, offline, and long-content
   states before build.

### 13.2 Anchor approval gate

Before broad feature UI implementation, approve together:

- onboarding;
- owner navigation/home;
- cashier billing;
- settings/company; and
- one table/object pair using Products.

These screens must establish enough of the system to prevent each later feature
from inventing its own style.

### 13.3 Component documentation

Use Storybook or an equivalent local component workbench after scaffolding.
Each shared component documents:

- purpose and when not to use it;
- variants and tokens;
- interaction and keyboard behavior;
- accessibility semantics;
- all visual states;
- long/localized content;
- standard and compact density where supported; and
- realistic retail examples.

### 13.4 Code controls

- Feature code does not hardcode colors, font sizes, radius, or shadows.
- Shared primitives are imported from the product design-system boundary.
- Accessibility linting and automated checks run in development and CI.
- Screenshots are captured at named viewport/scaling fixtures.
- Visual diffs are reviewed rather than automatically accepted.
- A design exception records reason, owner, scope, and review date.

## 14. Validation matrix

### 14.1 Viewports, operating systems, and scaling

At minimum test:

- 1366 x 768 at Windows 100% and 125% scaling. The taskbar and the title bar
  leave the app 1366 x 705 at 100% and about 1093 x 551 at 125%, so pictures are
  taken at those sizes, not at 1366 x 768;
- 1920 x 1080 at Windows 100%, 125%, and 150% scaling;
- representative macOS display scaling in maximized and ordinary windows;
- representative Linux GNOME and one additional common desktop environment at
  100% and fractional scaling where supported;
- 1024 x 768 as a constrained supported window where feasible;
- maximized and resizable non-maximized windows;
- product light theme and system high-contrast/forced-color modes; and
- 200% text zoom/reflow checks for core flows.

No button, total, table header, label, or error may overlap, clip critical text,
or become unreachable.

### 14.2 Input modes

- Keyboard only
- Mouse
- Barcode scanner
- Keyboard plus scanner under counter-speed repetition
- Touch where target hardware supports it
- Narrator/Magnifier on Windows
- VoiceOver/Zoom on macOS
- approved screen reader/magnifier path on Linux

### 14.3 Data stress

- Long product and vendor names
- Large INR totals and many invoice lines
- Multiple taxes/discounts/payment methods
- Missing optional data
- Very large product/transaction lists
- Long translated strings
- Slow printer or unavailable printer
- Interrupted backup/import/posting
- Unknown, duplicate, and malformed barcode

### 14.4 Automated and visual gates

- Unit tests for component states and keyboard behavior.
- axe or equivalent automated WCAG checks.
- Playwright end-to-end interaction and screenshot tests.
- Windows Narrator/high contrast/scaling, macOS VoiceOver/appearance/scaling,
  and Linux screen-reader/light-theme/high-contrast/scaling/desktop integration manual checks.
- Canvas/pixel or screenshot checks for blank, clipped, overlapping, or shifted
  regions where automation can detect them.
- Real-printer preview/output comparison for A4, 58 mm, and 80 mm profiles.

## 15. Real-user usability gates

The parents and representative cashier users test realistic tasks, not a design
tour. Initial tasks:

1. Create a company and understand where data is stored.
2. Add a product with size/color variants.
3. Add a vendor bill and verify stock increased.
4. Scan, discount, pay, finalize, and print a customer bill.
5. Exchange a size and understand the money difference.
6. Find today's business and the financial-year report.
7. Change/test a printer profile.
8. Verify and restore a backup in a safe test company.

Observe:

- task success without intervention;
- wrong turns and recovery;
- time and number of actions;
- fields/actions requiring explanation;
- hesitation before consequential actions;
- ability to state what stock/money changed; and
- confidence after completion.

A facilitator may ask what the user expects before a click but should not teach
the interface during the measured attempt. Findings become product issues with
severity and a retest condition.

## 16. Screen approval checklist

A screen is ready to build or merge only when:

- its user and primary task are named;
- one primary action is clear;
- navigation and record context are visible;
- layout matches a defined archetype;
- data is realistic and domain-specific;
- all important states are designed;
- keyboard/scanner flow is documented;
- consequence and recovery are clear;
- copy uses approved terminology and sentence case;
- contrast, focus, targets, labels, and semantics meet the baseline;
- 1366 x 768 (1366 x 705 inside the window) and scaling behavior are verified;
- no anti-slop rule is violated;
- visual hierarchy works without relying on color;
- the product manager has reviewed anchor-level changes; and
- a real-user test is planned or complete according to risk.

## 17. Open product-manager decisions

- Product name and logo. The accent is chosen for now (2026-12-03): blue-indigo
  `#385CC1` (§7.5); final once the name and logo are.
- Standard versus compact default for owner data tables after parent testing.
- Whether cashier billing uses a collapsed rail or a dedicated full-screen shell.
- Which keyboard shortcuts match the parents' current habits.
- Whether optional scan sounds help or annoy in the shop.
- First regional language and typeface validation.
- Exact target Windows display resolution, scale, touch capability, and input
  hardware plus the initial macOS and Linux certification matrix. Screen size
  (§10.3) lets a shop correct for a display scale that makes the app too big;
  the size that suits each certified screen is still to be found.

These decisions do not block low-fidelity workflow design. They must be resolved
before the affected component or pilot is finalized.

## 18. The owner's phone app

The owner's phone is a remote control for the one shop PC: it shows what is happening
in the shop and answers the counter's questions (approve a discount, a refund, a
forgotten PIN). The shop's data stays on the PC. The app is for Android only, built with
Kotlin and Jetpack Compose on Material 3, and its link to the PC is the same Rust code
as the PC's own (`crates/link`, given to Kotlin by UniFFI through `crates/phone`). It
lives in `mobile/android`.

### 18.1 Pictures and a few words

From the user (2026-12-15, on the first version: "too many words … the UX is not
intuitive enough", "use claymorphism"): if a screen needs sentences to explain itself,
the design has failed. Each phone screen has:

- one big picture (an icon in a flat tile) and a title of two to four words;
- the next step as a big button at the bottom, in reach of the thumb, with an icon and
  a short label ("Scan QR code", "Paste code", "Reconnect");
- state shown as icons, colours, and figures, not sentences: a chip for how the link
  travels (Wi-Fi, globe, cloud), the time there and back as a big number with bars for
  the last ones, a tick or a cross for what the owner answered;
- no explanations or instructions on screen. What a screen reader says can be fuller
  than what is shown.

A question from the PC arrives in two short parts, never a sentence: a title shown
large ("₹100 off") and what it is about ("Bill 1001").

### 18.2 Surfaces and actions

The phone looks new and modern (the user, 2026-12-22): one solid blue panel with the
page's figure, and round white pieces on a soft ground under it.

- One **Hero** panel a page: the product blue, 28 dp corners, the figure that matters
  largest (what is to be paid, what the bills came to, a product's price), at most two
  short lines with it. No gradients, glass, or shadows for show.
- Lists are stacks of rounded pieces 3 dp apart, with 24 dp corners at the ends of the
  stack; no divider lines between rows.
- Actions are full pills. A page's own tools are round icon buttons beside its title.
  Choices (days, brand, item) are chips, the chosen one filled with the accent.
- Brands and items get a tile with their letters on one of five soft colours, always the
  same colour for the same name (`PHONE_TILES`). It is decoration: the name is beside it.
- Loading shows the shape of what is coming, softly pulsing.
- Pairing offers Scan QR code, Paste code and Enter code. Read the clipboard
  only when the owner requests a paste. Open manual entry in a dialog with an aligned
  full-width field and Connect button. Show validation beside the field.
- The activity list shows each answer in words alongside the request and time.

### 18.3 One product, at home on Android

- The same as the PC: the colour family (§7.5), Lucide icons (§7.6), words (§9), money
  and figures with tabular numerals, and the receipt-and-rupee mark on a blue icon.
- Android's own: the phone's system font, back gesture, edge-to-edge layout, haptics,
  Android's permission prompts asked at the moment they are needed, and Android's own
  start screen with the app's icon.
- Not used: Material You's wallpaper colours. The product's colours stay, so the owner
  sees the same blue as on the shop PC, and the meaning colours keep the contrast they
  were checked for.

### 18.4 Light and dark

The phone app follows the phone's dark theme setting; the PC stays light only (§7.5).
The dark colours are one more set in `scripts/palette.py` (`PHONE_DARK`): the same hues,
with lightness turned over. The script checks both sets on the phone's pairs and that
`mobile/android/.../ui/Palette.kt` carries them, as it does for `theme.slint`.
The same shapes and spacing apply in both modes.

### 18.5 Type, size, and touch

- Sizes are in `sp`, so the phone's own font size setting applies everywhere, up to
  200%. Screens scroll rather than cut anything off, and buttons grow with their words.
- Type roles: the link test's figure 72 extra bold; a panel's figure 44 bold; the
  question's title 40 extra bold; page title 28 bold; heading 24 bold; subtitle 17 bold; body 16; buttons 18 bold. No text
  below 12 sp.
- Touch targets are at least 48 dp. The main button is full width and 60 dp tall; the
  Approve and Refuse buttons are 88 dp square with rounded corners.

### 18.6 Approvals

A diagnostic question in the link test rises from the
bottom over whatever is on screen, on a raised sheet: the PC's icon, the title large, the
detail under it, then a red cross (Refuse) and a green tick (Approve), side by side at
the same size, each with its word under it, Refuse on the left. The phone gives a short
buzz and screen readers read it out. Later phases add confirming with the phone's
fingerprint or screen lock, and notifications that carry no shop data.

### 18.7 Motion

Movement says what changed and never makes anyone wait (§7.8). Screens fade in while
growing from 97% (220 ms). The question sheet rises with a gentle spring that settles
without bouncing past its place; the big figure rolls to its
new value. The phone's own Remove animations setting turns these off.

### 18.8 Checking the phone app

Each screen is checked on the Android emulator in light and in dark, at the largest
font size, turned sideways (it keeps its place), and with the camera refused. Before a phase is done, it is checked on the
owner's real phone, on the shop's Wi-Fi and on mobile data.

### 18.9 Live counter

The live bill opens directly after pairing. Lead with the amount to pay and the
items. Keep variant, quantity × price, net and discount visible together. Show
the cashier and the chosen customer. Keep tax, rounding and credits under a
single Breakdown control. The connection test retains its separate timing view.

Locking the PC never closes the phone: the counter says "No one signed in", and Bills,
Dues and Products stay open. Use short, explicit states for this, an invalid bill, no items and a
saved sale. Drop the previous draft on every transition. Only a pending check
shows the matching digits. Keep the invitation out of history.

### 18.10 Returning to a paired counter

After pairing, lead with Reconnect. Disconnect keeps the pairing. Forget PC
asks for confirmation and returns to scanning. In Settings → Phones, show the
device, owner and connection state together. Remove requires the owner PIN.
Keep the till’s current draft, focus and payment inputs intact on reconnect.

### 18.11 Counter details

Breakdown and Margins open one at a time. Keep the current items and amount
visible. A low price gets a written warning even with margins closed. Line
figures share a right edge. Use a dash for an unavailable percentage. Show
the held count beside the cashier only when there are held bills. Their items
and totals stay out of the current bill.

### 18.12 Counter, Bills, Dues, Tailoring, and Products

The unlocked app has five places along the bottom, always in reach: Counter (the live
bill), Bills, Dues, and Products, each a picture with one word. The words are all one
size: the phone's own, or the largest at which the longest fits its place, so none is
cut at 200%. Tapping the place already open goes back to its first page. Leaving the app
locks it and forgets the place; only opening WhatsApp (§18.21, §18.23) keeps it open,
for five minutes. An approval request comes over whatever is open, and closes back onto
it.

Bills opens on today, held bills first. Nothing else loads until it is asked for: 7 days,
a range of dates, All, or a search by bill number or customer, each a page at a time with
Show more. The panel at the top has the count and the total of everything asked for, not
only of what has loaded. A row has the customer, the time, the number, how it was paid,
and the total, with a word when it is due, returned, or cancelled. A tap opens the whole
receipt with the live counter's rows; Back returns to the same position. At large font
sizes amounts go below their label.

A shop PC that has not been updated shows today's bills only, and Dues and Products say
"Update the shop PC".

### 18.13 Owner decisions

Show Ask owner on a new bill when a compatible phone is connected or a paired owner can reconnect.
Keep the original checkout visible behind a waiting dialog with cancel, hold
and PIN actions. On Android, open the complete bill with the customer, cashier,
exceptions, every line, margins, totals and proposed payment. A line's Discount
action opens a focused editor with presets and exact entry. Show the recalculated
bill before any decision. Put Reject on the left and Approve on the right after
the receipt. Confirm the total and reason in a dialog. The cashier finishes on
the PC.

Make Hold bill the primary action while waiting. Free the scanner at once
after saving the draft. On the phone, identify a held bill in the review
title. In Held bills, align the customer and time on the left, a status
pill and a single action on the right. Show Cancel request while pending
and Open when ready. Keep the next customer's checkout in place when a
reply arrives. A signed-in owner can finish a discount-only exception
directly. Employees see the same neutral prompt as before.

### 18.14 Away from the shop

Use one Reconnect action for Wi-Fi and mobile data. Name remote access to
bills and approvals when the owner matches a phone. Keep the live status
label and use a globe for an internet route. When the phone is offline,
show Queued in the waiting dialog and keep Hold bill available. Opening
the app brings the owner to the oldest pending request first.

### 18.15 Connection settings and alerts

In Settings → Phones, place Enable remote connection above the paired
phones. It starts on. Its supporting line names the scope and available networks. Off
keeps local access. A code that works only on the shop's Wi-Fi says so beside it. Changing the setting keeps the pairing and asks the
owner to reconnect. Make the full row clickable, with Tab focus and Space
to change the setting. Show the saved value only after the change succeeds.

On Android, show the last contact time above Reconnect. Use an Approval
alerts switch on the live counter. Ask permission only on opt-in. A blocked
permission offers Notification settings. Keep notifications generic and
open the protected counter to decide. Clear alerts when the request ends
or the owner returns. Local-only alerts stop on disconnect.

### 18.16 Approval alerts when closed

Keep one Approval alerts switch on Android. With remote access enabled
the owner turns on background delivery in the same app. Show Even when
closed after setup. Otherwise use While connected. No mode picker,
companion installation or account setup. Use a quiet, generic Android
status notification while listening. The counter remains usable during
registration and the switch can be turned off.

A closed-app notification opens the saved counter through the usual device
unlock. Show the full pending bill with its current prices. A delayed tap
must never silently switch to a different request. If the request ended,
show Request closed and keep Reconnect available. No direct approval action
or bill information belongs on the lock screen.

### 18.17 Optional shop relay

Keep Relay beside Link phone in Settings → Phones. Only show it when
remote access is on. Show Automatic or Custom on the button. Editing
reveals one address field and Check and save. Support Enter, inline errors
and Cancel while checking. When a custom relay exists, Use automatic
restores the default without a network check. Changing the route keeps
pairings. Show Reconnect on the phone when a paired device needs it.

### 18.18 Phone approval history

Use **Approvals**, beside the title of Bills, for the paired owner's decisions
across dates. Show newest first, with Approved or Declined,
time, cashier, customer if named, total and any resulting invoice number.
Reuse the itemised receipt with the reason and original amounts. Keep it
read-only. Back returns to the same list position. Show more
adds the older ones.

### 18.19 Download the Android app

Under Settings → Phones, keep the Android download separate from Link
phone. The Download app button and the phone camera code point to the
same compatible GitHub APK. Show the download even with remote access off
or a phone already paired. Hide it during pairing and relay editing so
there is only one code to scan. If the browser cannot open, keep the code
available.

### 18.20 Products

Read from the shop PC each time and never kept on the phone, where stock would soon be
wrong. The first page is a grid of the shop's items, or its brands, under the shop's own
words for them, each with how many products it has. A tap lists that item's products;
chips above the list change the item or the brand and, when the item has any, choose a
sub-item. The search box finds a product by name, size, colour, or code within what is
chosen. A row has the price and the pieces left; a product's page has every size and
colour, "None left" in words as well as red, and pieces still at an older price marked so.

### 18.21 Sending a bill on WhatsApp

A finished bill's page ends with one green WhatsApp button. The shop PC makes the same
A4 PDF it prints, and the phone opens WhatsApp on the customer's chat with the PDF and
one line of words; the owner presses send there. With both WhatsApp and WhatsApp
Business the phone asks which, and with neither it opens Android's own share sheet. The
customer's mobile number is never shown in the app and reaches the phone only for that
tap, here and for a reminder (§18.23). The phone's copy of the PDF is deleted
afterwards. Cancelled and held bills have no button.

### 18.22 Updating the phone app

When there is a newer version, one soft-blue pill, "Update app", shows on the first screen
under the main button and at the top of Counter; never on a price decision, and nothing
when the app is up to date or there is no internet. It turns into "Downloading · 45%", then
Android asks. If it fails it says "Update failed · Try again". The first screen has the
app's version in small grey text at the bottom.

### 18.23 Dues and reminders

Dues says how much is still to come and from whom. The panel has the total and the number
of customers. A row has the customer with their letters, the amount, and how long the oldest
of it has waited, in the warning colour once it is long enough for a reminder by the shop's
own setting; "Reminded 12 Dec" goes under the name. The longest unpaid is first, and nobody
leaves the list until they have paid, however often they were reminded. Stitching money
belongs to the tailoring business and is not here.

A customer's page has what is left on each unpaid bill, "of ₹2,000" when part of it is paid,
and old dues. A bill opens its receipt. The page ends with one green WhatsApp button, which
opens the customer's chat with the reminder typed in, in the same words as Dues on the PC (§5.4); the
owner presses send there. The words name a bill only when all the money is on that one. A
customer who asked for no messages shows "Call only" and one without a mobile "No mobile
number", with no button. Someone reminded today is asked about first ("Reminded today",
Send again). WhatsApp opens itself or not at all: a browser would keep the number and words.

The app cannot see whether the message went, so it asks on the way back: "Reminder sent?",
with Not sent on the left and Sent on the right, the same sheet as §18.6. Nothing else closes
it, and it comes back after a lock or a lost connection. Only Sent is recorded, on the PC,
once a day for each customer.

### 18.24 Tailoring

Tailoring has the stitching orders, and it is where a customer is measured. It is a business
of its own: its money is on its own orders and in no total of the shop's.

The orders are in short lists with their numbers (To stitch, Ready, Money left, All). A row
has the customer, the garments, what is left to pay, and the day it is due, in the warning
colour when it is close or late. An order has each garment's measurements, its dates, every
payment, and what is left. Change on a garment corrects its measurements. Once it is handed
over, its stitching bill goes on WhatsApp as any bill does (§18.21). Charges, dates, advances
and handing over stay on the PC.

Measure is the one big button, and asks one thing to a page: who, which garment, the numbers.
Someone new needs a mobile and a name; a mobile the shop has already is that customer. The
last numbers are filled in, and "was 42" stays beside one that is changed. The number keypad
comes with ¼, ½ and ¾ above it and ABC for a word; Next goes to the next one. The numbers are
on the PC at once: an order being typed there for that customer fills in, except where
something was typed.

What is measured for a garment is the owner's own list, the same one as on the PC (§5.7). Type
over a name to change it, move it up, or take it off; orders booked before keep theirs. It
opens from Garments, or from the numbers page while measuring, where what is typed stays.

Nothing is saved over something changed on the PC meanwhile, nor the other way round: it says
"Changed on the PC", loads the new numbers, and keeps what was typed. Numbers being typed wait
in memory over a lock or a lost connection, never in the phone's storage.

## 19. Revision history

| Date | Version | Change |
| --- | --- | --- |
| 2026-12-28 | 0.43 | Tailoring on the phone, from the user (the owner wants his stitching orders there and to take measurements in the app, because it is easier than on the computer): a fifth place along the bottom (§18.12) with the orders, measuring one question to a page, and his own list of what is measured, the same as the PC's (§18.24). |
| 2026-12-26 | 0.40 | Dues on the computer too, from the user ("dues are not only for the phone, it should be on the computer app also"): a page of its own after Returns & exchanges, with who owes, their bills, Collect, and the reminder (§5.4). It takes the place of the Owe money filter and the Owes money list on Customers, and dues leave Reminders today (§4.1, §4.3). |
| 2026-12-25 | 0.39 | Dues on the phone, from the user ("track how much is left to come from a customer, which customer … always there in the mobile one", with a WhatsApp message straight to them): a fourth place along the bottom (§18.12), who owes with the longest unpaid first, each unpaid bill, and a reminder on WhatsApp that is recorded only when the owner says it went (§18.23). |
| 2026-12-25 | 0.38 | Whose it is, and what was ordered, from the user (a bill or an order in the wrong name could not be put right): Change customer beside the name on bills and stitching orders, one window for both; Edit order in the booking form until it is handed over, then its measurements and notes only (§5.5). |
| 2026-12-25 | 0.37 | Price tags, from the user (they came out faint): a Darkness choice in Settings → Printers, tried by the test sticker before it is saved, heavier small words on tags, and no second print by itself of anything that may be partly on paper (§6.3). |
| 2026-12-25 | 0.36 | Bills paid in part, from the user: a Part paid tick on New bill in place of "Split / later", what is left in a strip under To pay, and Finish asking who pays the rest (§6.2); the bill window shows Paid and Left to pay and collects the rest on that bill, with one Collect window for the whole app and the money box on its copies (§5.5). |
| 2026-12-23 | 0.35 | The phone app updates itself (§18.22), from the user, so that it is installed by hand only once more. |
| 2026-12-22 | 0.34 | The vendor bill's lines, from the user's photo of the shop's screen (the bottom edge of every box was missing, and choosing One code for all put another box under each line, "very ugly and unusable"): frames drawn over their boxes, and their code scanned in a window and shown in the Tags box (§8.1). |
| 2026-12-22 | 0.33 | The phone app, from the user (send any bill on WhatsApp, see bills of any day and products on request, and "it should look new and modern"): one blue panel and round pieces in place of the flat bordered look (§18.2); Counter, Bills, and Products along the bottom (§18.12, §18.20); sending a bill (§18.21). On the PC the menu always shows the page that is open, a key held down presses a button once, and Enter on a saved bill prints, then starts the next (§8.6). |
| 2026-12-20 | 0.32 | Lists and money on an order, from the user (at hand over nobody at the counter could see what was paid or left to collect; the tailoring lists repeated each other and had no dates): what is still to be collected is the largest figure on its page, its window and its printed copies, with every payment and its day (§5.5, §7.1); lists of one page never repeat each other and go by one day they show (§5.3); stitching jobs and measurements leave Settings for Tailoring (§5.7). |
| 2026-12-19 | 0.31 | Windows on a short screen (§8.7), from the user (the buttons of Tag design were below the edge of the shop's screen): the title and the buttons always show and the middle scrolls, widths follow bigger text, and checks are made at the room a 1366 x 768 screen really leaves (§14.1), with wider and taller text than a Mac draws. |
| 2026-12-19 | 0.30 | Direct owner APK download and phone camera code (§18.19). |
| 2026-12-19 | 0.29 | Read-only Android approval history (§18.18). |
| 2026-12-19 | 0.28 | Optional relay in phone settings (§18.17). |
| 2026-12-19 | 0.27 | Single-app Android alerts with one switch (§18.16). |
| 2026-12-18 | 0.26 | Closed-app approval alerts and request-specific reconnect (§18.16). |
| 2026-12-18 | 0.25 | Owner control of remote access and Android approval alerts (§18.15). |
| 2026-12-18 | 0.24 | Mobile data and queued owner requests (§18.14). |
| 2026-12-16 | 0.23 | Held approval states and owner discount checkout (§18.13). |
| 2026-12-15 | 0.22 | Role-specific pricing details on bills and reports. |
| 2026-12-15 | 0.21 | Review complete bills and preview discounts before an owner decision (§18.13). |
| 2026-12-15 | 0.20 | Today and read-only receipts on Android (§18.12). |
| 2026-12-15 | 0.19 | Aligned code entry (§18.2), live margins and held count (§18.11). |
| 2026-12-15 | 0.18 | Remembered phones (§18.10). Reconnect on Android and remove access on the PC. |
| 2026-12-15 | 0.17 | Live counter (§18.9). Show the itemised bill first and put details behind one tap. |
| 2026-12-15 | 0.16 | Design trial for review. Flatter phone controls, direct code entry, labelled activity, visible desktop navigation overflow, a highlighted amount due and shared table headers. |
| 2026-12-15 | 0.15 | The owner's phone app (§18), from the user ("too many words", "use claymorphism"): pictures and a few words on every screen, the next step as a big button at the bottom, state as icons, colours and figures; a soft clay style for the phone only (the PC stays flat); a question in two short parts; the product's own colours on Material 3, not wallpaper colours; light and dark follow the phone (a dark set checked in `scripts/palette.py`); the phone's font size respected; 48 dp targets, 88 dp Approve and Refuse |
| 2026-12-13 | 0.14 | Control dimensions (§7.3) and buttons (§8.1), from the user (a long vendor bill took too much height for each line): vendor bill lines are one 40 px row each with 32 px boxes, a deliberate exception, taking a second row only where the screen is too narrow; a three-way choice repeated on every line of a table is one box that says it in words, changed with ← → |
| 2026-12-12 | 0.13 | Home (§4.3), from the user (customers at the counter could read the shop's figures): no takings, dues, or money totals on Home; each figure on its own page. The app opens on New bill after signing in, not on Home |
| 2026-12-12 | 0.12 | Application shell (§4.1): a Tools group with the Barcode generator, a page of its own for printing QR code and barcode labels with any words, apart from the shop's stock |
| 2026-12-10 | 0.11 | Keyboard and scanner (§8.6), from the user's father (Enter did not move on outside three screens; capitals only on product names): Enter moves on from every box on every screen and window, with stops at the main button and a box's own action; every box writes a capital at the start of each word, with its exceptions; tick boxes drawn by the app so Enter passes over them |
| 2026-12-06 | 0.10 | Screen size (§10.3), from the user (every screen felt too big, with too much scrolling): one setting for the whole shop, 80% to 125% of the computer's own display scale, applied to the whole window at once |
| 2026-12-04 | 0.9 | Colour (§7.5) as one OKLCH family with its generator and checks (`scripts/palette.py`), accent `#385CC1`; a dark navigation rail with a light work area (§4.1); motion tokens, Less movement, and the computer's reduce-motion setting (§7.8). From the user: the look, colour, and feel of SolidCraft |
| 2026-12-03 | 0.8 | Report (§5.6), from the user (reports not usable for an older person): period days always visible and editable, a fixed order of rows, and a headline-figures band (`KpiBand`) above the table |
| 2026-12-01 | 0.7 | Counter billing (§6.2), from the user: the customer bar opens on the mobile number box with Walk-in as a tick; a new mobile is added there with a name; Finish asks who the bill is for until one is chosen |
| 2026-12-01 | 0.6 | Counter billing (§6.2): the customer leads the bill in a full-width bar above the scan box with Add customer (F4), no longer a secondary card above the totals |
| 2026-11-18 | 0.4 | Replaced React Aria/Electron with Slint: product-owned `.slint` components, tokens as Slint globals, explicit accessible properties, bundled Devanagari fallback font, and a product high-contrast token set; Phase 0 proof criteria updated |
| 2026-07-19 | 0.3 | Made the product light-only across supported operating systems while retaining high-contrast and forced-color accessibility support |
| 2026-07-16 | 0.2 | Made the design OS-agnostic and platform-adaptive for Windows, macOS, and Linux; selected style-free React Aria primitives; added a platform adaptation boundary and cross-platform test matrix |
| 2026-07-16 | 0.1 | Established the product design promise, Fluent-based component foundation, operational screen archetypes, anchor screens, visual tokens, accessibility, anti-slop rules, workflow, and validation gates |
