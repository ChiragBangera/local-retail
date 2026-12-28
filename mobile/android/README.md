# The owner's phone app (Android)

The shop owner's phone is a remote control for the one shop PC. This is its Android app:
Kotlin and Jetpack Compose on Material 3, with the product's colours, flat controls,
icons and short labels (UI/UX foundation §18). The link to the PC is the same Rust code the PC uses (`crates/link`),
given to Kotlin through UniFFI by `crates/phone`.

## Install

In **Settings → Phones**, scan the Android download code with the phone's
camera. **Download app** opens the same [signed APK on GitHub](https://github.com/ChiragBangera/local-retail/releases/download/android/local-retail-owner.apk).
It is always the newest version. Use Android 8 or later on a 64-bit ARM phone. The download code is public
and contains no shop information. **Link phone** creates a separate,
temporary pairing code to scan inside Local Retail.

If you installed the earlier debug APK, keep it until you have access to the
shop PC. The release has a different signing key. Remove the old phone link
on the PC, uninstall the debug app, install the signed APK, then pair again
and enable alerts. The shop's bills stay on the PC.

## Updates

From 1.1.2 the app looks for a newer version on GitHub when it is opened, at most once an
hour. **Update app** then shows on the first screen and on the counter. Tap it, and confirm
when Android asks. The first time, Android also asks to allow installs from Local Retail.
The phone stays linked to the shop PC. The download is used only when it is exactly the
file the release names, and Android refuses an app signed with another key. From 1.1.0 or
earlier, install the new version over the old app by hand once.

## Live counter

Open the desktop demo with `cargo run -p retail_app -- --demo`. Sign in as the
demo owner (2580) and choose **Settings → Phones → Link phone**. Scan the
invitation, tap **Paste code** or use **Enter code → Connect**. Compare the
six digits on both screens. Only if they match, choose **Match and share** and enter the
owner PIN on the PC. Add, discount, hold or finish items at the till.

The phone follows the current bill. Tap **Breakdown** for tax, rounding
and credits. **Margins** shows the discounted unit price, safe price and
estimated contribution margin from the till. The bill percentage uses revenue
after discounts and tax, stock cost and the configured allowance. A missing
cost or service leaves the bill margin blank (—). Held bills are counted
separately and do not contribute to the current sale.

## Bills

**Bills** opens on today, held bills first. Choose **7 days**, **Dates**, **All** or
search by bill number or customer to load others, 40 at a time. The phone reads each
list and receipt on demand and does not keep them. Viewing a hold uses the till's
current preview and leaves the cart in place. A completed receipt uses the saved prices
and payments. Tailoring bills are not listed.

**WhatsApp** on a finished bill has the PC make the PDF and opens WhatsApp with it
attached, on the customer's chat when the bill has a mobile number. Press send there.
WhatsApp may ask you to pick the chat. The phone's copy is deleted afterwards. Without
WhatsApp, Android's share sheet opens.

**Approvals**, beside the title of Bills, lists your phone decisions across dates, newest
first. Tap one to see the bill and reason as recorded at the time. The invoice number
appears once the cashier uses the approval to complete the sale. History is read-only.

## Dues

**Dues** has the money still to come and who owes it, the longest unpaid first. Open a
customer for what is left on each bill and any old dues, and tap a bill for its receipt.
Stitching money is not included.

**WhatsApp** opens the customer's chat with a reminder typed in, whether or not they are
in the phone's contacts. Press send there. The words come from the PC (**Dues →
Messages and days…**). Back in the app, answer **Reminder sent?**: only
**Sent** is recorded on the PC, once a day for each customer, and shows in the customer's
history. After more than five minutes in WhatsApp the app has locked itself, and asks
once it is unlocked. If the connection dropped, tap **Reconnect** and it asks then.
Customers without a mobile, or who asked for no messages, have no button.

A customer's mobile number reaches the phone only when you tap **WhatsApp**. The app does
not show or keep it.

## Tailoring

**Tailoring** has the stitching orders: to stitch, ready, with money left, or all. Open one
for its measurements, dates and payments. **Change** corrects a garment's measurements, and
once the order is handed over its stitching bill can go on WhatsApp. Charges, dates,
advances and handing over stay on the PC.

**Measure** takes a customer's measurements. Choose the customer, or **New customer** with a
mobile and a name, then the garment. The last numbers are filled in: change what differs and
tap **Save**. They are on the PC at once, and fill in on that customer's next order.

**Garments**, beside it, is the list of what is measured for each one,
the same as **Tailoring → Jobs and measurements** on the PC. Type over a name to change it,
move it up, take it off, or add one. Orders already booked keep theirs.

If something was changed on the PC meanwhile, the app says **Changed on the PC** and nothing
is saved over it. **Load the new ones** keeps what you typed. What is being typed stays over
a lock or a lost connection until the app is closed.

## Products

Pick an item or a brand, then narrow by the other one or by sub-item, or search by name,
size, colour or code. Prices and pieces left are read from the PC each time.

Bills of other days, WhatsApp and products need Local Retail 1.0.26 or later on the shop
PC. Until it is updated the phone shows today's bills. **Dues** needs a version newer
than 1.0.27, and **Tailoring** one newer than 1.0.31.

Nobody has to be signed in on the PC: while it is locked the counter says **No one signed
in**, and everything else still opens. Before 1.0.31 locking the PC closed them.

### Outside the shop

The phone connects over any Wi-Fi or mobile data. **Settings → Phones → Enable
remote connection** on the shop PC is on unless an owner turns it off (it started
off before 1.0.30). The setting applies to all paired owners. Changing it
disconnects active phones. Pairings and pending requests remain in place.
With it off, the PC accepts local network connections only.

The PC must be on, online and running Local Retail. Open the phone app over Wi-Fi or
mobile data, tap **Reconnect** and unlock the phone. Everything but the live bill opens
even while the PC is locked; the live bill and discount reviews need someone at the till.

With remote access on, the counter and phone try direct routes and can
use iroh's public relays by default. The PC publishes its relay location under the
pairing's public shop key.
The phone looks up that key if the shop changes networks. The service can
see connection metadata. Bills and decisions travel inside the encrypted
connection. Remote access depends on service and network availability.
When remote access is off, the phone may still try to look up the saved
key. The PC stops publishing and accepts only local connections. Local
billing works offline. Removing a phone on the PC ends both routes.

### Optional PC relay

Most shops can leave **Relay · Automatic** unchanged. To use an existing
iroh relay, sign in as an owner on the PC, open **Settings → Phones**,
enable remote access and select **Relay · Automatic**. Enter the relay's
HTTPS hostname, optionally with a port, and select **Check and save**.
For example, use the form `https://relay.example.org:8443`. The server
must run a compatible iroh relay with a trusted TLS certificate. Paths,
credentials, query parameters and IP literals are unsupported.

The check uses a temporary identity. If it fails, the previous route stays
active. After a change, tap **Reconnect** on the phone. Existing pairings
and pending reviews survive, and the original review deadline still applies.
To recover from a relay outage, choose **Relay · Custom → Use automatic**.
Turning remote access off keeps the choice for later and stops using the
relay on the PC.

This setting selects the PC's relay. Direct connections, public endpoint
discovery, the phone's relay selection and encrypted alert delivery are
separate. A custom relay alone does not make every service self-hosted.

### Ask the owner

Select the customer or Walk-in customer. With an owner phone paired,
use **Ask owner** to request a price decision before entering a discount. If
Finish needs approval, choose **Ask owner's phone** or use the owner's PIN.

On the unlocked phone, review the items, exceptions and payment breakdown.
**Discount** on an eligible line lets the owner preview a percentage or a fixed
rupee amount off that whole line. The PC recalculates the proposal. Exchanges
keep their existing discount restrictions. Scroll to **Approve** or **Reject**,
choose a reason or type one and confirm. Only an approved proposal changes the
counter. The cashier checks the payment and finishes the bill on the PC.

When the phone is offline the request waits on the PC. The owner needs to
open the app and reconnect. The phone shows the last successful contact.

### Approval alerts

Turn on **Enable remote connection** on the PC, then **Approval alerts**
on the paired phone. Allow notifications when asked. Local Retail handles
delivery in the same app. No additional app, account or server setup is
needed. An existing opt-in from the companion-app build migrates on the
next unlocked connection to an updated PC.

**Even when closed** uses a quiet Android foreground service. The PC must
stay running, signed in and online. The phone needs internet. If the phone
loses signal the app reconnects and checks for a still-valid alert. Android
battery restrictions, force-stop or a relay outage can delay or prevent
delivery. Reopen Local Retail after a force-stop. For a local-only PC,
**While connected** ends when you disconnect. Manual reviews work without
notification permission.

Tapping **Owner approval required** reconnects and opens the full current
bill after device unlock. A closed request cannot open a different bill.
The oldest pending request is actionable first. Holding or editing it
does not send a second alert. The five-minute deadline still applies.

The phone subscribes directly to a random topic on ntfy.sh over HTTPS.
The relay can observe delivery metadata. Web Push encryption protects the
opaque reference and times. Receipts, customer data, prices and approval
credentials stay off the push service. The phone protects subscription
keys with Android Keystore. The counter stores the subscription encrypted
with a key derived from the local pairing secret. Turn off **Approval alerts**
to unregister. Removing the phone on the PC revokes access and deletes
the subscription.

### Held requests

Choose **Hold bill** while waiting to serve another customer. The phone shows
requests in order. Open **Held bills** to see the decision or cancel a pending
request. Open an approved bill to check payment and finish. Holding a bill
leaves stock available for other sales.

The five-minute window starts when the cashier asks. The phone can reconnect
during that window. Cancellation, expiry, lock or restart ends the request
and preserves the original held bill. A changed checkout needs a fresh
decision if it still requires an override. A signed-in owner can finish a
discount-only exception on a new sale without entering a PIN again.
Only the connected counter supports phone decisions.
The separate link test cannot approve a sale.

Each owner can pair one phone. Use **Disconnect** on Android to leave the
counter and **Reconnect** to return. Use a phone with a screen lock for shop
data. The demo skips the device credential prompt and resets on desktop exit.

- **Lost phone** — choose **Settings → Phones → Remove** on the PC and confirm
  with an owner PIN. Switching off an owner also removes that pairing.
- **New PC** — remove the old pairing on the PC,
  tap **Forget PC** on Android and scan a new code.
- **After restoring data on a new PC** — link again. Each saved phone requires
  its own local key file next to the shop database. Keep these files private.
  They are excluded from shop backups.

The phone keeps a single encrypted reconnect record in Android's no-backup
folder using Android Keystore. It keeps no bills on disk, except a PDF while it is being sent. Reconnection can
still use the saved local IP address and UDP port when internet is down.

To verify the public relay separately, run
`cargo test -p retail_link --features system-roots remote_counter_round_trip -- --ignored`.
The test uses disposable identities, disables direct phone routes and checks
reconnection with and without a cached relay address.

To check the PC relay setting, run
`cargo test -p retail_link --features system-roots --test relay -- --include-ignored`.
This needs internet access. It checks local isolation, an unreachable relay,
and reconnecting to an explicitly selected public relay from both a local
pairing and one with a stale relay address.

## Building

You need the Android SDK with platform 37.1 and NDK 30.0.16248370, a JDK (17 or newer), Rust with
the `aarch64-linux-android` target, and `cargo-ndk`:

```bash
rustup target add aarch64-linux-android
```

```bash
cargo install cargo-ndk
```

Point `local.properties` at the SDK (`sdk.dir=/path/to/Android/sdk`), then build from
this folder:

```bash
./gradlew assembleDebug
```

Gradle builds the Rust core for the phone with cargo-ndk and writes its Kotlin bindings
into `app/build` before compiling the app, so nothing generated is kept in the repository.
An emulator on an Intel computer also needs `x86_64`: add the Rust target
`x86_64-linux-android` and build with `-PrustAbis=arm64-v8a,x86_64`.

### Publishing an Android update

Increase `versionCode` and `versionName` in `app/build.gradle.kts`. Keep the asset name
`local-retail-owner.apk`: links and installed apps rely on it.

Run `./gradlew assembleRelease lintRelease testDebugUnitTest`. Test installation
and an upgrade from the previous version before publishing.

Commit and push, write the release message in a file, then run
`scripts/publish-phone.sh <version> <message file>` in a terminal. It shows the
message, asks for the password of the Android key, signs the app, checks the key,
package ID and version, and attaches the APK and its SHA-256 checksum to the
Android tag on GitHub Releases, without taking "latest" from the desktop updater. It then
replaces the app and `phone-latest.txt` in the `android` release, whose address never
changes: the PC's download code opens that app, and installed apps read that file.
Keep the signing key and passwords outside the repository.

## Connection test only

1. On the computer: `cargo run -p retail_app -- --link-test` opens the PC's side, a
   window with a QR code. Or `cargo run -p retail_link --example shop` does the same in
   a terminal and asks the phone a question each time Enter is pressed.
2. Install the app (`./gradlew installDebug`) and open Local Retail on the phone.
3. Scan the code, paste its text, or choose Enter code (the emulator cannot scan; with adb,
   `adb shell input text <code>` types it into the box).

## Look

`app/src/main/java/localretail/phone/ui/Palette.kt` carries the colours worked out in
`scripts/palette.py`, which checks them; change a colour there first. Icons are Lucide,
like the PC's: put the SVG in `icons/` and run `python3 icons/to-android.py`.
