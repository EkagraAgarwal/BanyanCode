//! A run where things go wrong: a busy provider, a broken build and an agent that fails for good.

use super::kit::{self, Actor, Edit, HOME, Story, change, create};
use super::{Beat, Id, Millis, Scenario, Seed};

pub const SCENARIO: Option<Scenario> = Some(Scenario {
    id: "recovery",
    title: "A run that breaks and recovers",
    about: "The provider is busy, a build breaks and one agent fails. Watch the lead read the error, start again with a smaller task and finish.",
    seed,
    script,
    reply,
});

const TOO_LONG: &str = "The request is 139,400 tokens. This model takes 131,072 at most.";
const BUSY: &str = "Too many requests right now. Please slow down.";

fn refund() -> Edit {
    change(
        "src/payments/refunds.ts",
        1,
        &[
            "+import { sendRefundReceipt } from \"../mail/send-receipt\";",
            " import { payments } from \"./payment-service\";",
            " ",
            " export async function refund(bookingId: string, amount: Money) {",
            "-  return payments.refund(bookingId, amount);",
            "+  const refund = await payments.refund(bookingId, amount);",
            "+  await sendRefundReceipt(refund.owner, refund.amount);",
            "+  return refund;",
            " }",
        ],
    )
}

fn owner() -> Edit {
    change(
        "src/payments/payment-service.ts",
        44,
        &[
            "   async refund(bookingId: string, amount: Money) {",
            "     const booking = await findBooking(bookingId);",
            "-    return provider.refund(booking.paymentId, amount);",
            "+    await provider.refund(booking.paymentId, amount);",
            "+    return { owner: booking.owner, amount };",
            "   },",
        ],
    )
}

fn receipt() -> Edit {
    change(
        "src/mail/send-receipt.ts",
        18,
        &[
            "   return mailer.send(owner.email, render(\"receipt\", { owner, amount }));",
            " }",
            "+",
            "+export function sendRefundReceipt(owner: Owner, amount: Money) {",
            "+  return mailer.send(owner.email, render(\"refund-receipt\", { owner, amount }));",
            "+}",
        ],
    )
}

fn template() -> Edit {
    change(
        "src/mail/templates.ts",
        63,
        &[
            "   \"receipt\": \"Hello {owner.name}, we received {amount}.\",",
            "+  \"refund-receipt\": \"Hello {owner.name}, we sent {amount} back to your card.\",",
            " };",
        ],
    )
}

fn test() -> Edit {
    create(
        "test/payments/refund-receipt.spec.ts",
        &[
            "import { expect, test } from \"bun:test\";",
            "import { refund } from \"../../src/payments/refunds\";",
            "import { outbox } from \"../helpers/outbox\";",
            "",
            "test(\"a refund sends one receipt\", async () => {",
            "  await refund(\"booking-7\", money(80));",
            "  expect(outbox().map((mail) => mail.template)).toEqual([\"refund-receipt\"]);",
            "});",
        ],
    )
}

fn story(now: Millis) -> Story {
    let mut s = Story::new(now, "mend");
    let mut lead = s.actor("lead", "orchestrator", kit::muse("high"), HOME);
    let mut payments = s.actor("payments", "coder", kit::deepseek(), HOME);
    let mut mail = s.actor("mail", "coder", kit::kimi(), HOME);
    let mut wording = s.actor("wording", "coder", kit::deepseek(), HOME);
    let mut second = s.actor("second", "coder", kit::deepseek(), HOME);

    lead.open(&mut s, 0, "Send a receipt after a refund", None);
    lead.asked(
        &mut s,
        "Owners get a receipt when they pay, but nothing when we refund them. Send them a receipt for refunds too.",
    );
    lead.step(&mut s);
    lead.think(
        &mut s,
        "This touches three places: the refund itself, the mail that goes out, and the wording of that mail. They can be done side by side.",
    );
    lead.read(&mut s, "src/payments/refunds.ts", 52, "3 export async function refund(bookingId: string, amount: Money) {\n4   return payments.refund(bookingId, amount);\n5 }", 5_000);
    lead.read(&mut s, "src/mail/send-receipt.ts", 34, "17 export function sendReceipt(owner: Owner, amount: Money) {\n18   return mailer.send(owner.email, render(\"receipt\", { owner, amount }));", 4_000);
    lead.wait(6_000);
    lead.step(&mut s);
    lead.say(
        &mut s,
        "Three agents can work on this at the same time:\n\n- **Payments** calls the new mail after a refund.\n- **Mail** adds the function that sends it.\n- **Wording** writes the text, in the same tone as our other mails.",
    );
    let pay = lead.delegate(
        &mut s,
        &mut payments,
        "Payments: send the mail after a refund",
        "After a refund, call sendRefundReceipt(owner, amount) from src/mail/send-receipt.ts. Another agent adds that function. Run bun run build when you are done.",
    );
    let send = lead.delegate(
        &mut s,
        &mut mail,
        "Mail: add the refund receipt",
        "Add sendRefundReceipt(owner, amount) to src/mail/send-receipt.ts. It sends the refund-receipt template. Add a test for it.",
    );
    let write = lead.delegate(
        &mut s,
        &mut wording,
        "Wording: write the refund text",
        "Read all our mail templates and every place that uses them. Then add a refund-receipt template that matches their tone.",
    );
    s.opens(wording.at + 5_200);

    mail_waits(&mut s, &mut mail);
    build_breaks(&mut s, &mut payments);
    wording_fails(&mut s, &mut wording);
    lead.lose(&mut s, write, &wording, TOO_LONG);
    lead.collect(&mut s, send, &mail);
    lead.collect(&mut s, pay, &payments);

    lead.step(&mut s);
    lead.think(
        &mut s,
        "The wording agent failed because it read too much, not because the job is hard. I asked it to read every template and every place that uses them. It needs one file.",
    );
    lead.say(
        &mut s,
        "Payments and mail are done. The wording agent failed: I told it to read every mail we have, and that was more than its model can take in at once. Trying the same thing again would fail the same way.\n\nI am starting a new agent with a smaller task: one file, one new line.",
    );
    let again = lead.delegate(
        &mut s,
        &mut second,
        "Wording, second try: one file only",
        "Open only src/mail/templates.ts. Add a refund-receipt template below the receipt template, in the same tone. Do not read other files.",
    );
    smaller_task(&mut s, &mut second);
    lead.collect(&mut s, again, &second);

    lead.step(&mut s);
    lead.say(&mut s, "That worked. Now I will build and test all of it together.");
    lead.shell(
        &mut s,
        "bun run build && bun test test/payments test/http/payments-api.spec.ts",
        "Built 131 files\n12 pass\n0 fail\nRan 12 tests in 1.2s",
        0,
        2_800,
    );
    lead.step(&mut s);
    lead.say(
        &mut s,
        "Owners now get a receipt when you refund them. The build works and all 12 payment tests pass.\n\nThree things went wrong on the way:\n\n- The provider was busy twice. The mail agent waited and then went on by itself.\n- The first build failed, because the refund did not say who the owner is. The payments agent fixed that.\n- One agent failed for good. Its work was done by a second agent with a smaller task. The failed one stays in the list, so you can read what happened.",
    );
    lead.finish(&mut s);
    s
}

fn mail_waits(s: &mut Story, mail: &mut Actor) {
    mail.step(s);
    mail.read(
        s,
        "src/mail/send-receipt.ts",
        34,
        "18   return mailer.send(owner.email, render(\"receipt\", { owner, amount }));",
        900,
    );
    mail.read(s, "src/mail/mailer.ts", 71, "22 export const mailer = { send(to: string, body: string) {", 900);
    mail.edit(s, &receipt(), 1_200);
    mail.at = mail.at.max(s.cut + 200);
    mail.step(s);
    mail.retry(s, 2, 3_400, "provider.rate-limit", 429, BUSY);
    mail.retry(s, 3, 4_600, "provider.rate-limit", 429, BUSY);
    mail.think(
        s,
        "The function is in place. A test should show that one refund sends one mail, and that it is the right one.",
    );
    mail.edit(s, &test(), 1_200);
    mail.step(s);
    mail.say(
        s,
        "`sendRefundReceipt` is in `src/mail/send-receipt.ts`, with a test. The test needs the `refund-receipt` template, so it can only pass once that is there.",
    );
    mail.finish(s);
}

fn build_breaks(s: &mut Story, payments: &mut Actor) {
    payments.wait(400);
    payments.step(s);
    payments.read(s, "src/payments/refunds.ts", 52, "4   return payments.refund(bookingId, amount);", 1_000);
    payments.edit(s, &refund(), 1_500);
    payments.at = payments.at.max(s.cut + 4_000);
    payments.step(s);
    payments.shell(
        s,
        "bun run build",
        "src/payments/refunds.ts(6,34): error TS2339: Property 'owner' does not exist on type 'ProviderRefund'.\nerror: script \"build\" exited with code 2",
        2,
        2_600,
    );
    payments.step(s);
    payments.think(
        s,
        "The refund comes straight from the payment provider, and that does not know our owners. The booking does.",
    );
    payments.say(s, "The build failed. The refund does not carry the owner, so there is nobody to send the receipt to. The payment service loads the booking anyway, so it can pass the owner along.");
    payments.read(
        s,
        "src/payments/payment-service.ts",
        140,
        "44   async refund(bookingId: string, amount: Money) {\n45     const booking = await findBooking(bookingId);\n46     return provider.refund(booking.paymentId, amount);",
        1_000,
    );
    payments.edit(s, &owner(), 1_300);
    payments.shell(s, "bun run build", "Built 131 files", 0, 2_300);
    payments.step(s);
    payments.say(s, "A refund now sends the receipt. The first build failed because the owner was missing. I fixed that in `src/payments/payment-service.ts`, and the build works.");
    payments.finish(s);
}

fn wording_fails(s: &mut Story, wording: &mut Actor) {
    wording.wait(200);
    wording.step(s);
    wording.think(s, "I will read the templates first, then every place that sends one.");
    let files = [
        ("src/mail/templates.ts", 2_050),
        ("src/mail/send-booking-confirmation.ts", 1_480),
        ("src/mail/send-expiry-warning.ts", 1_330),
        ("src/mail/send-passkey-fallback.ts", 1_210),
    ];
    for (path, lines) in files {
        wording.read(s, path, lines, "1 // the whole file", 700);
    }
    wording.step(s);
    let files = [
        ("src/mail/unsubscribe.ts", 1_640),
        ("src/notifications/notification-templates.ts", 2_310),
        ("src/notifications/email-preferences.ts", 1_580),
    ];
    for (path, lines) in files {
        wording.read(s, path, lines, "1 // the whole file", 900);
    }
    wording.wait(1_500);
    wording.step(s);
    wording.fail(s, "provider.invalid-request", 400, TOO_LONG);
}

fn smaller_task(s: &mut Story, second: &mut Actor) {
    second.wait(200);
    second.step(s);
    second.grep(
        s,
        "receipt",
        "src/mail/templates.ts",
        "63   \"receipt\": \"Hello {owner.name}, we received {amount}.\",",
        1_000,
    );
    second.edit(s, &template(), 1_500);
    second.step(s);
    second.say(s, "Added one line to `src/mail/templates.ts`: \"Hello {owner.name}, we sent {amount} back to your card.\" It sits right below the receipt text and starts the same way.");
    second.finish(s);
}

fn seed(now: Millis) -> Seed {
    let edits = [refund(), owner(), receipt(), template(), test()];
    kit::seed(
        now,
        story(now).split(),
        &["ses_other_payments", "ses_other_exports", "ses_other_runbook", "ses_other_dates"],
        edits.iter().map(Edit::diff).collect(),
    )
}

fn script(now: Millis) -> Vec<Beat> {
    story(now).split().beats
}

fn reply(session: &Id, text: &str, now: Millis) -> Vec<Beat> {
    kit::reply(story(now), session, text, now)
}
