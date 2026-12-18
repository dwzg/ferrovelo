# Ferrovelo UI design

This design comes out of a study of today's bike computers (Garmin Edge,
Wahoo ELEMNT, Hammerhead Karoo, Coros Dura, Bryton, Beeline and others),
what riders complain about, and e-paper practice ([the research, with
sources](research/bike-computer-ui.md)). All images here are
rendered by the simulator through the same code the board runs.

<p>
<img src="ui/data.png" width="180" alt="Data page">
<img src="ui/map.png" width="180" alt="Map page with the next turn">
<img src="ui/group.png" width="180" alt="Group page">
<img src="ui/data-climb.png" width="180" alt="Data page on a climb">
</p>

## Principles

1. **One glance, one number.** The most important value is huge (cap height
   182 px, about 20 mm). Everything is placed so that a single short look
   finds it. Nothing on a ride page needs reading, only recognising.
2. **Buttons own the ride.** Wet screens and gloves defeat touchscreens.
   This is the most common complaint about every touch bike computer. So
   everything needed while riding works with the two buttons alone. Touch
   is for setup while stopped.
3. **Change rarely.** On e-paper, showing an image costs nothing and
   changing it costs time, power and ghosting. So a minimalist UI is
   mainly one that changes rarely, not just one that shows little. Values
   are redrawn only when their shown digits change. Context appears in
   one band. Full flashes happen only at natural breaks.
4. **Dark cockpit.** Like an airliner's overhead panel, the status row shows
   almost nothing when all is well. Problems appear as inverted tags.
5. **Old must look old.** E-paper keeps the last image forever, so a frozen
   value looks exactly like a live one. Stale data is struck through with
   white stripes and says how old it is. The sleep card says since when it
   has been asleep.
6. **Layout never moves.** Every element has a fixed box. Digits are
   tabular and right-aligned, so a changing value never shifts its
   neighbours and partial updates stay small.
7. **No colour, no grey for live content.** Black on white, 1-bit, for
   everything that changes while riding: fast partial updates move
   pixels cleanly between those two levels, while greys drift (we measured
   this, see `bring-up.md`). Grey appears only in the map. Where a design
   would use colour (gradient bins, rider state), Ferrovelo uses shape,
   fill and hatching.

## Type

One typeface: **Roboto Condensed Bold** (Apache 2.0). Its condensed digits
are the tallest that fit the 540 px width. It is rasterised to 1-bit
bitmaps by `tools/fontgen` (`crates/ferrovelo-core/fonts/build.sh`).

| Font | Use | Cap height | At 75 cm |
|---|---|---|---|
| HERO | the one big value | 182 px (19.8 mm) | 91′ |
| BIG | data fields | 85 px (9.2 mm) | 42′ |
| MEDIUM | drawer numbers, titles | 59 px (6.4 mm) | 29′ |
| TEXT | street and rider names | 33 px (3.6 mm) | 16′ |
| LABEL | labels, units, hints | 26 px (2.8 mm) | 13′ |

In-vehicle display guidance asks for 20–30 arc minutes for critical values
and 16′ for static ones. Every value is at 29′ or more. Labels are smaller
because their position is learned after one ride. These sizes still need
timed glance tests on a bike: no published study covers head units.

Labels are upper case and letter-spaced; values never are.

## Grid

The panel is 540 × 960 portrait (234 ppi).

```
  0 ┌──────────────────────────────┐
    │ 14:07     ● ○        ● 83% ▮ │ status row: clock, page dots, rec, battery
 48 ├──────────────────────────────┤
    │                              │ page body
    │                              │
752 ├──────────────────────────────┤
    │                              │ bottom band: the drawer, or the page's
960 └──────────────────────────────┘ last row of fields
```

Margins are 20 px. Rules are 2 px black. Each area draws its rules inside
itself, so one area can be redrawn without touching its neighbour.

## Pages

BOOT steps through the pages; the dots in the status row show where you
are. A page change is a full, clean refresh.

| Data | Map | Group |
|---|---|---|
| <img src="ui/data.png" width="200"> | <img src="ui/map.png" width="200"> | <img src="ui/group.png" width="200"> |

**Data** shows the hero (speed) and up to six fields in rows of two. Its
fields come from one **ranked list** (`ride::DATA_FIELDS`). A field without
a value, because no sensor or route is present, gives its place to the
next one. So the page is always full and nobody has to design layouts by
hand. This is the idea behind Wahoo's "Perfect Zoom", and Hammerhead
learned the hard way that free-form layouts break font scaling. The whole
units of the hero are in HERO, the decimal is smaller beside them: `27`
reads at a glance, `.4` is there if you want it.

<img src="ui/data-no-sensors.png" width="200" alt="Data page without sensors">

**Map** keeps two fields above the map and the next turn below it,
permanently while following a route. The rider marker sits two thirds down
so more road ahead is visible. Other riders appear as boxes with their
three letters; the ones off the map sit at the edge with their distance.

**Group** (only in a group ride) is the **peloton ladder**. A vertical
strip of road shows every rider at their gap ahead of or behind you, on a
square-root scale so the riders near you spread out and the far ones still
fit. Next to it a list runs front to back with gaps. A rider asking to
wait is framed. A rider calling SOS is inverted. A rider not heard for a
while is struck through. Garmin's GroupRide needs a phone and mobile data
and "freezes in time" without them. This works on LoRa alone.

## The drawer

The bottom band shows the page's last fields, until something needs
attention. Then the **drawer** covers them. Nothing else on the page moves,
and only this band is refreshed. When several things compete, the most
urgent wins:

1. your own call (WAIT or SOS sent, and how to take it back)
2. another rider's SOS (inverted), then another rider's "wait"
3. off route (inverted, with the distance back to the route)
4. the next turn, about 15 s ahead and at least 200 m out (always on the
   map page)
5. the current climb

| Turn | Climb | Rider waits | Off route |
|---|---|---|---|
| <img src="ui/data-turn.png" width="160"> | <img src="ui/data-climb.png" width="160"> | <img src="ui/group.png" width="160"> | <img src="ui/map-off-route.png" width="160"> |

- **Turn:** a white arrow on a black square, the most salient thing on the
  page; the distance, the street; and a **four-step countdown** (200 m,
  100 m, 50 m, now). Each step is one quick update, not a ticking number.
- **Climb:** gradient here, the next 500 m as five 100 m blocks whose
  height and hatching show the gradient, a marker for where you are in the
  first block, distance and metres to the top, and **"climb 2 of 4"**.
  Riders ask other brands for that count most often. There are five
  gradient bins (below 3 %, 3–6, 6–9, 9–12, 12 and up), drawn as hatch
  density from white to black.
- **Off route:** one inverted warning with the way back. It does not nag
  you into U-turns.
- **Calls:** WAIT is a thick black frame, SOS is inverted, and both name a
  button and what it does.

## Full screens

| Ready | Route list | Ride saved | SOS countdown | SOS received | Asleep |
|---|---|---|---|---|---|
| <img src="ui/ready.png" width="150"> | <img src="ui/routes.png" width="150"> | <img src="ui/summary.png" width="150"> | <img src="ui/sos-countdown.png" width="150"> | <img src="ui/sos-received.png" width="150"> | <img src="ui/sleep.png" width="150"> |

- **Ready** after waking shows a checklist (GPS, sensors, route, map,
  group) with filled, open or missing marks, and how to start. You can
  also just ride off: recording starts when you move.
- **Ride saved** shows the distance as hero, the ride's profile as a solid
  silhouette, and four numbers. You can resume for a few minutes,
  because riders end rides by accident.
- **SOS countdown** gives time to cancel a mistaken SOS. Any button
  cancels.
- **SOS received** takes the whole screen, inverted, with a large arrow
  towards the rider and their distance. It stays until BOOT acknowledges
  it, and then it stays in the drawer.
- **Asleep** is the card e-paper keeps for free. A black band says at once
  that this is not a live screen, and it shows since when it has been
  asleep, the last ride and the battery.

## Buttons and touch

Each input has one job. The UI uses the two buttons on the left side, by
the names printed on the board, and the touch screen only where the bike
is standing still. PWR and RST on the right side are left to the board.

| Input | Does |
|---|---|
| **BOOT** press | the next page; from the ready screen, the ride pages; from the summary, back to ready. Also wakes the board |
| **IO48** press | start, pause, resume (and resume a ride just saved) |
| **IO48** hold 3 s | while paused: save and end. From 0.5 s the RESUME tab becomes a bar that fills up; it acts at 3 s, so you know when to let go, and letting go before then does nothing |
| either button | "seen" on another rider's SOS; cancels the SOS countdown |
| **touch** | the tabs beside the buttons, SAVE & END while paused, and the ready screen's ROUTE row, which opens the route list; only on the ready screen and the route list, while paused and on the summary, never on the ride pages while riding |
| **touch** the bottom band (group ride) | "wait for me" on or off; hold 3 s for the SOS countdown (5 s, a tap or press cancels it), hold 3 s again to end the SOS |

**Tabs beside the buttons.** Like an e-reader, the screen says what each
button does right beside it: BOOT sits at y 585 and IO48 at y 698 on the
left edge (portrait). While riding, slim black marks show where they are
and cover nothing. Everywhere else, each tab is labelled, and on the
screens where touch works, touching it does what pressing the button does:

| Screen | beside BOOT | beside IO48 |
|---|---|---|
| Riding | mark | mark |
| Paused | NEXT PAGE | RESUME (SAVE & END below, in the bottom band) |
| Ready | RIDE PAGES | START |
| Route list | BACK | START |
| Ride saved | DONE | RESUME, with the minutes left |
| SOS countdown | CANCEL | CANCEL |
| A rider's SOS | SEEN | SEEN |
| Asleep | WAKE | |

The layouts leave the left edge free at those heights where a tab is
labelled. BOOT's tabs are outlined and small, IO48's black and big: IO48
starts and stops things.

A ride also starts by itself when you ride off. Pausing stops recording
points: the gap counts neither as distance nor as riding time. There is no
sleep gesture: the board sleeps by itself 5 minutes after a ride is saved
(the time it can still be resumed), after 15 minutes without input with no
ride going, and after 30 minutes without moving on the battery.

<img src="ui/ready.png" width="200" alt="Ready"> <img src="ui/data-paused.png" width="200" alt="Paused"> <img src="ui/data-holding.png" width="200" alt="Holding IO48 to save"> <img src="ui/summary.png" width="200" alt="Ride saved">

Diagnostics: hold IO48 while pressing RST for rulers along the edges and a
cross wherever the screen is touched.

## Refresh policy

| What | Update | Today |
|---|---|---|
| Drawer (call, turn step, climb block) | partial, band only, on the event | calls: yes; turns and climbs: with the next page redraw |
| Values | partial, when the shown digits change | whole page, partial, when anything shown changed, at most every `REDRAW_SECS` |
| Status row | partial, row only, on a change | with the page |
| Map | partial as the rider moves | yes |
| Page change, start, stop | full flash, on the event | page change: yes |
| Hygiene | full flash every `PARTIALS_PER_FULL` partials | yes |
| Sleep card | full flash, then panel off | yes |

## Not built yet

- Pairing sensors by touch.
- Climb detection that fills `RideData::climb`. That needs elevation along
  the route.
- Street names for turns. That needs matching the route to the map.
- "Heard by 5 of 6" acknowledgements for calls.
- A touch editor for the ranked field lists; files on the card meanwhile.
- Experiments: a daylight-margin bar (time to sunset against time to home)
  and water and café stops along the route from the offline map.
