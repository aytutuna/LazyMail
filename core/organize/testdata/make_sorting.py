#!/usr/bin/env python3
"""Writes sorting.json: 500 invented emails with the folder each belongs in.

Senders, brands and people are made up and use reserved example domains. Run it again to
regenerate the same file (the seed is fixed).
"""
import json
import random
import sys
from typing import cast

rng = random.Random(20261129)

FIRST = ["Alex", "Maya", "Noah", "Priya", "Liam", "Sofia", "Ben", "Hana", "Omar", "Elena",
         "Jack", "Mina", "Theo", "Ana", "Kofi", "Ruth", "Ivan", "Lena", "Marc", "Zoe"]
CITY = ["Lisbon", "Denver", "Osaka", "Montreal", "Nairobi", "Oslo", "Austin", "Lima", "Porto", "Cairo"]
MONTH = ["January", "February", "March", "April", "May", "June", "July", "August", "September",
         "October", "November", "December"]
DAY = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday"]
ITEM = ["a cast iron skillet", "two paperbacks", "wireless earbuds", "a roll of washi tape",
        "running socks (3 pairs)", "a ceramic planter", "a desk lamp", "coffee beans, 1 kg",
        "a phone case", "a set of mixing bowls", "dog treats", "a yoga mat"]
TOPIC = ["urban gardening", "rust and wasm", "sourdough", "small business taxes", "film photography",
         "trail running", "home networking", "typography", "personal finance", "birdwatching",
         "city cycling", "open source funding"]
COURSE = ["Biology 101", "Calculus II", "World History", "Intro to Python", "Art and Design",
          "Chemistry Lab", "English Literature", "Statistics"]
PROJECT = ["Atlas", "Harbor", "Beacon", "Nimbus", "Cobalt", "Juniper"]
DOC = ["budget draft", "launch plan", "contract redlines", "design spec", "Q3 forecast", "onboarding guide"]
DEVICE = ["a Windows PC in Toronto", "an iPhone in Calgary", "a Mac in Ottawa", "an Android phone in Halifax",
          "a new browser in Vancouver"]


def values(brand):
    return {
        "brand": brand,
        "first": rng.choice(FIRST),
        "n": rng.randint(10000, 99999),
        "total": f"{rng.randint(8, 420)}.{rng.randint(0, 99):02d}",
        "amt": f"{rng.randint(12, 1800)}.{rng.randint(0, 99):02d}",
        "item": rng.choice(ITEM),
        "month": rng.choice(MONTH),
        "date": f"{rng.choice(MONTH)} {rng.randint(1, 28)}",
        "day": rng.choice(DAY),
        "code": rng.randint(100000, 999999),
        "last4": rng.randint(1000, 9999),
        "city": rng.choice(CITY),
        "city2": rng.choice(CITY),
        "flight": f"{rng.choice('ABCDEFGHJK')}{rng.choice('MNPQRSTW')}{rng.randint(100, 998)}",
        "pct": rng.choice([15, 20, 25, 30, 40, 50, 60]),
        "topic": rng.choice(TOPIC),
        "issue": rng.randint(12, 240),
        "course": rng.choice(COURSE),
        "project": rng.choice(PROJECT),
        "doc": rng.choice(DOC),
        "q": rng.randint(1, 4),
        "time": f"{rng.randint(9, 15)}:{rng.choice(['00', '15', '30', '45'])}",
        "device": rng.choice(DEVICE),
        "grade": rng.choice(["A", "A-", "B+", "B", "B-", "C+"]),
        "nights": rng.randint(2, 9),
    }


# Each folder: brands as (display name, local part, domain), subjects and bodies. A brand that
# turns up under two folders with the same address is a mixed sender.
SPEC = {
    "Receipts": dict(
        brands=[
            ("Fernwood Goods", "hello", "fernwoodgoods.example"),
            ("Linden Books", "orders", "lindenbooks.example"),
            ("Quillby Electronics", "receipts", "quillby.example"),
            ("Marrow Coffee Roasters", "orders", "marrowcoffee.example"),
            ("Oakline Hardware", "noreply", "oaklinehardware.example"),
            ("Tidepool Pet Supply", "orders", "tidepoolpets.example"),
            ("RidgeRun Sports", "order-update", "ridgerun.example"),
            ("Harbor Kitchenware", "service", "harborkitchen.example"),
        ],
        subjects=[
            "Your order #{n} is confirmed", "Receipt for your purchase", "Thanks for your order, {first}",
            "Order #{n} has shipped", "Your invoice for order #{n}", "Your {brand} receipt",
            "Payment received for order #{n}", "Your order #{n} was delivered",
        ],
        bodies=[
            "Hi {first}, thanks for shopping with {brand}. Order #{n}: {item}. Total charged: ${total}. You can track the parcel from your account.",
            "Your order #{n} is on its way. Items: {item}. Subtotal ${total} including tax. Keep this email as your receipt.",
            "Receipt. Order #{n} placed on {date}. {item}, ${total}. Paid with the card ending {last4}. Questions about your order? Reply to this email.",
            "We have received your payment of ${total} for order #{n} ({item}). A delivery estimate is in your account.",
            "Delivered: order #{n}. We left your parcel at the front door. Items: {item}. If something is wrong, start a return within 30 days.",
        ],
    ),
    "Bills": dict(
        brands=[
            ("Cedar Valley Electric", "billing", "cedarvalleyelectric.example"),
            ("Bluewater Utilities", "billing", "bluewaterutil.example"),
            ("Northlight Mobile", "bill-ready", "northlightmobile.example"),
            ("Summit Internet", "billing", "summitinternet.example"),
            ("Greenline Gas", "accounts", "greenlinegas.example"),
            ("Maple Mutual Insurance", "payments", "maplemutual.example"),
            ("Parkside Property Management", "rent", "parksidepm.example"),
        ],
        subjects=[
            "Your {month} bill is ready", "Payment due {date}: ${amt}", "Invoice {n} from {brand}",
            "Reminder: your payment is due in 3 days", "Your statement is available",
            "Your {month} premium notice", "Amount due ${amt}",
        ],
        bodies=[
            "Your {month} bill is ready. Amount due: ${amt}. Pay by {date} to avoid a late fee. Pay online or set up automatic payments.",
            "This is a reminder that ${amt} is due on {date}. Account ending {last4}. If you already paid, thank you.",
            "Invoice {n}. Service period {month}. Total ${amt}. You can view the full breakdown and pay in your account.",
            "Your insurance premium of ${amt} is due {date}. Your policy stays active as long as payment arrives on time.",
            "Rent for {month} is due on the 1st. The amount is ${amt}. Payments can be made through the resident portal.",
        ],
    ),
    "Banking": dict(
        brands=[
            ("Redmaple Bank", "alerts", "redmaplebank.example"),
            ("First Prairie Credit Union", "service", "firstprairiecu.example"),
            ("Harborline Bank", "statements", "harborlinebank.example"),
            ("Northgate Financial", "noreply", "northgatefinancial.example"),
            ("Cobalt Card Services", "alerts", "cobaltcard.example"),
            ("Tallpine Savings", "info", "tallpinesavings.example"),
        ],
        subjects=[
            "Your {month} statement is ready", "Deposit received: ${amt}", "Transfer of ${amt} completed",
            "Low balance alert", "Card ending {last4} was used", "Your account summary",
            "Interac transfer received",
        ],
        bodies=[
            "A deposit of ${amt} was made to your chequing account ending {last4} on {date}. Your available balance is shown in online banking.",
            "Your {month} statement for the account ending {last4} is now available. Sign in to online banking to view it.",
            "Your transfer of ${amt} to savings was completed on {date}. Reference {n}.",
            "Alert: your balance fell below $100 on the account ending {last4}. Add funds to avoid fees.",
            "Your card ending {last4} was used for a purchase of ${total} on {date}. If you did not make this purchase, call us.",
        ],
    ),
    "Newsletters": dict(
        brands=[
            ("The Weekly Fern", "editor", "weeklyfern.example"),
            ("Dev Notes Weekly", "hello", "devnotesweekly.example"),
            ("Garden Gazette", "news", "gardengazette.example"),
            ("Morning Ledger", "digest", "morningledger.example"),
            ("Pixel & Paper", "letters", "pixelandpaper.example"),
            ("Trail Talk", "newsletter", "trailtalk.example"),
            ("Cloudbox", "news", "cloudbox.example"),
        ],
        subjects=[
            "Issue #{issue}: {topic}", "This week in {topic}", "{topic}: what we learned this month",
            "The {brand} digest, {date}", "Five links on {topic}", "{brand} #{issue}",
        ],
        bodies=[
            "Welcome to issue #{issue}. This week: a long read on {topic}, three tools we liked, and your reader mail. Forward this to a friend. Unsubscribe at the bottom of this email.",
            "Good morning. Here is what happened in {topic} this week, with links. Thanks for reading. You are receiving this because you subscribed. Unsubscribe any time.",
            "In this issue: how readers approach {topic}, a short interview, and a reading list. View this email in your browser or manage your subscription.",
            "{first} wrote in to ask about {topic}, so we dug in. Plus: our favorite finds of the week. Read online. Unsubscribe.",
        ],
    ),
    "Promotions": dict(
        brands=[
            ("Velvet Outlet", "deals", "velvetoutlet.example"),
            ("Zephyr Shoes", "offers", "zephyrshoes.example"),
            ("BrightBox Meals", "hello", "brightbox.example"),
            ("Cascade Furniture", "sales", "cascadefurniture.example"),
            ("Orbit Gadgets", "promo", "orbitgadgets.example"),
            ("Fernwood Goods", "hello", "fernwoodgoods.example"),
            ("Redmaple Bank", "alerts", "redmaplebank.example"),
        ],
        subjects=[
            "{pct}% off everything this weekend", "Last chance: sale ends tonight", "Don't miss out, {first}",
            "Free shipping on orders over $50", "New arrivals you'll love", "Your exclusive offer inside",
            "Members save {pct}% today only",
        ],
        bodies=[
            "Our biggest sale of the season: {pct}% off everything until Sunday. Use the code SAVE{pct} at checkout. Shop now. Unsubscribe from promotional emails.",
            "{first}, we saved something for you: free shipping on orders over $50 and early access to new arrivals. Offer ends {date}.",
            "Last chance. The sale ends tonight at midnight. {pct}% off bestsellers and an extra gift with every order over ${total}.",
            "Open a new account this month and get a ${amt} bonus. Limited time offer, terms apply. Learn more on our website.",
            "Meet the new collection. Take {pct}% off your next order with your loyalty code. Hurry, while stocks last.",
        ],
    ),
    "Accounts and security": dict(
        brands=[
            ("Auth Hub", "no-reply", "authhub.example"),
            ("Cloudbox", "security", "cloudbox.example"),
            ("Flowdesk", "accounts", "flowdesk.example"),
            ("Notely", "no-reply", "notely.example"),
            ("Streamline", "security", "streamline.example"),
            ("Summit Internet", "billing", "summitinternet.example"),
        ],
        subjects=[
            "Your verification code is {code}", "Password reset requested", "New sign-in from {device}",
            "Security alert: unusual activity", "Confirm your email address", "We've updated our terms of service",
            "Your password was changed",
        ],
        bodies=[
            "Your verification code is {code}. It expires in 10 minutes. If you did not request it, ignore this email.",
            "We received a request to reset your password. Use the link below within 1 hour. If this was not you, secure your account.",
            "A new sign-in to your account was detected from {device} on {date}. If this was you, no action is needed. If not, change your password now.",
            "Please confirm your email address to finish setting up your account. Your confirmation code is {code}.",
            "We are updating our terms of service and privacy policy effective {date}. You do not need to do anything.",
        ],
    ),
    "Travel": dict(
        brands=[
            ("Skyharbor Airlines", "bookings", "skyharbor.example"),
            ("Stayly Hotels", "reservations", "stayly.example"),
            ("Rail Nordic", "tickets", "railnordic.example"),
            ("Wanderbook", "confirm", "wanderbook.example"),
            ("Driveaway Car Rental", "reservations", "driveaway.example"),
        ],
        subjects=[
            "Your flight to {city} is confirmed", "Check-in opens for your trip to {city}",
            "Booking confirmation {flight}", "Your hotel reservation in {city}", "Boarding pass for flight {flight}",
            "Your train tickets, {city} to {city2}", "Your rental car pickup in {city}",
        ],
        bodies=[
            "Your flight {flight} from {city} to {city2} departs on {date}. Check in online 24 hours before departure. Booking reference {n}.",
            "Your reservation at {brand} in {city} is confirmed for {nights} nights from {date}. Check-in from 3 pm.",
            "Your tickets for the {date} train from {city} to {city2} are attached. Show the QR code to the conductor.",
            "Pick up your rental car in {city} on {date}. Bring your driver's licence and the card used to book. Confirmation {n}.",
            "Check-in is now open for flight {flight} to {city}. Your boarding pass is attached. Gate information will follow.",
        ],
    ),
    "School": dict(
        brands=[
            ("Ms. Alvarez, Westfield Elementary", "m.alvarez", "westfield-elementary.example"),
            ("Registrar's Office", "registrar", "elmfordcollege.example"),
            ("Prof. Haldane", "haldane", "elmfordcollege.example"),
            ("Westfield Parent Council", "council", "westfield-elementary.example"),
            ("Learning Portal", "no-reply", "learnportal.example"),
            ("Mr. Okafor, Grade 9 Science", "okafor", "northridge-school.example"),
        ],
        subjects=[
            "Assignment {q} is due {day}", "Parent-teacher conferences", "Course syllabus update",
            "Your grade for {course} has been posted", "School closed on Friday", "Field trip permission form",
            "Exam schedule for {course}",
        ],
        bodies=[
            "Hello families, the field trip permission form is due {day}. Please return the signed form with your child. Thank you.",
            "Your grade for {course} has been posted to the learning portal. Your final mark is {grade}. See the portal for comments.",
            "Reminder: assignment {q} for {course} is due {day} at noon. Late work loses 10 percent per day.",
            "Parent-teacher conferences are on {date}. Sign up for a 15 minute slot using the link below.",
            "The registrar's office will close early on {day}. Course registration for next term opens on {date}.",
        ],
    ),
    "Work": dict(
        brands=[
            ("Dana Whitfield", "dana.whitfield", "brightforge.example"),
            ("Tom Reyes", "treyes", "brightforge.example"),
            ("Priya Nair", "pnair", "brightforge.example"),
            ("Client: Larkspur Studio", "accounts", "larkspurstudio.example"),
            ("Jon Becker", "jon", "brightforge.example"),
            ("HR Team", "people", "brightforge.example"),
        ],
        subjects=[
            "Meeting notes: {project}", "Can you review the {doc}?", "Q{q} planning", "Re: {project} timeline",
            "Standup moved to {time}", "Client call follow-up", "Action items from {day}",
        ],
        bodies=[
            "Hi, can you review the {doc} before {day}? I added comments in the shared folder. Let me know if the {project} timeline still works.",
            "Notes from today's {project} meeting: we agreed on the next milestone, Tom owns the rollout, and the client wants an update on {day}.",
            "Quick heads up: standup is moving to {time} tomorrow. Please send your status before then.",
            "Following up on our call. The client approved the revised scope for {project}. Next step is the Q{q} budget.",
            "Thanks for sending the {doc}. A few edits attached. Can we sync for 15 minutes this week?",
        ],
    ),
    "Personal": dict(
        brands=[
            ("Mom", "mom.kowalski", "inbox.example"),
            ("Jordan Lee", "jordan.lee", "inbox.example"),
            ("Sam", "sam.rivera", "inbox.example"),
            ("Aunt Rosa", "rosa.martin", "inbox.example"),
            ("Priya", "priya.s", "inbox.example"),
            ("Chris Dubois", "chris.dubois", "inbox.example"),
        ],
        subjects=[
            "Dinner on Saturday?", "Photos from the trip", "Happy birthday!", "Call me when you can",
            "Re: weekend plans", "Did you see this?", "Coming to visit in {month}",
        ],
        bodies=[
            "Hey {first}! Are you free for dinner on Saturday? We were thinking of that new place downtown. Let me know.",
            "Here are the photos from the trip. The one at the lake is my favorite. Hope you are doing well, talk soon.",
            "Happy birthday!! Hope you have a great day. Let's get together soon, it has been too long.",
            "Call me when you can, nothing urgent. Just want to catch up. Love you.",
            "We are thinking about coming to visit in {month}. Would that work for you? We can bring the kids.",
        ],
    ),
}

VAGUE_SUBJECTS = ["Quick question", "Following up", "Hi", "Document attached", "FYI", "Re: (no subject)",
                  "Fwd:", "ok thanks", "Invitation", "Checking in", "One more thing", "Hello", "Can we talk?",
                  "Re: Re:", "see below", "Thoughts?"]
VAGUE_BODIES = [
    "Hi, just following up on my last note. Let me know what you think.",
    "Can you take a look when you get a chance? Thanks.",
    "Sending this along. See attached.",
    "Hello, I wanted to reach out about something. Do you have a few minutes this week?",
    "ok thanks",
    "Forwarding this to you. No need to reply.",
    "Hi {first}, it was nice to meet you. Let's keep in touch.",
    "Thoughts on this? I am not sure what to do.",
    "Is this still available? Please let me know.",
    "Just checking in. Hope all is well.",
]
VAGUE_DOMAINS = ["inbox.example", "mailbox.example", "fastbox.example", "webmail.example", "postbox.example"]

rows = []
PER = 45

for folder, spec in SPEC.items():
    for _ in range(PER):
        name, local, domain = rng.choice(cast(list[tuple[str, str, str]], spec["brands"]))
        v = values(name)
        rows.append(dict(
            from_name=name,
            from_addr=f"{local}@{domain}",
            subject=rng.choice(cast(list[str], spec["subjects"])).format(**v),
            body=rng.choice(cast(list[str], spec["bodies"])).format(**v),
            folder=folder,
        ))

people = [(f"{f} {l}", f"{f.lower()}.{l.lower()}") for f in FIRST[:12] for l in ("Stone", "Weaver", "Hart", "Quinn")]
rng.shuffle(people)
for i in range(50):
    name, local = people[i % 25]
    v = values(name)
    rows.append(dict(
        from_name=name,
        from_addr=f"{local}@{rng.choice(VAGUE_DOMAINS)}",
        subject=rng.choice(VAGUE_SUBJECTS),
        body=rng.choice(VAGUE_BODIES).format(**v),
        folder="Unsure",
    ))

rng.shuffle(rows)
date = 1_760_000_000
for i, r in enumerate(rows, 1):
    date += rng.randint(900, 20000)
    r["id"] = i
    r["date"] = date

out = sys.argv[1] if len(sys.argv) > 1 else "sorting.json"
with open(out, "w", encoding="utf-8") as f:
    f.write("[\n")
    f.write(",\n".join(json.dumps(r, ensure_ascii=False) for r in rows))
    f.write("\n]\n")
print(len(rows), "emails,", len({r["from_addr"] for r in rows}), "senders")
