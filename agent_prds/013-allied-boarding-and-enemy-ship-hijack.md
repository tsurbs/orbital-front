# PRD 013: Allied Starfighter Boarding, Pad/Hangar Transfer & Empty Enemy Ship Hijacking

## 1. Objective

Expand **ORBITAL FRONT**'s seamless on-foot-to-cockpit transitions so the player can board **any starfighter owned by their team** (parked, nearby allied AI-piloted, or via remote cockpit transfer from an empty friendly landing pad or cruiser hangar) as well as **any empty (`PilotKind::Parked`) enemy starfighter**—while preserving the iconic Dominion Interceptor hull chassis on hijacked enemy craft and strictly forbidding hijacking occupied enemy AI ships.

---

## 2. Core Contracts

### 2.1 Chassis Preservation (`Starfighter::chassis_faction`)
- `Starfighter` tracks both:
  - `faction: Faction`: active combat allegiance (determines friend-or-foe targeting, laser/plume color, HUD/radar affiliation, and hangar repair eligibility).
  - `chassis_faction: Faction`: original hull chassis initialized from spawn `faction`.
- `Starfighter::mesh_id()` renders `MeshId::DominionFighter` when `chassis_faction == Faction::Dominion` and `MeshId::VanguardFighter` otherwise.
- Hull armor tint (`SHIP_TINTS`) and wingtip muzzle-flash offsets follow `chassis_faction`, so hijacking a Dominion Interceptor lets the player fly the angular Dominion airframe with Vanguard blue bolts/plumes and allied protection.
- When a destroyed pad or hangar ship respawns at its home base, both `faction` and `chassis_faction` reset to the owning pad/cruiser faction.

### 2.2 Three-Tier Boarding & Hijack Priority (`World::find_boarding_candidate`)
Evaluated on foot (`player.alive && player.in_ship_id.is_none()`) in strict priority order:

| Priority | Eligibility | Prompt | Behavior on `[E]` |
|---|---|---|---|
| **1 — Parked Ship (`<= 22 m`)** | Nearest alive `PilotKind::Parked` ship within `22 m` (friendly, neutral, OR enemy — including Dominion pads & `IDS SOVEREIGN` open hangar) | Friendly/Neutral: `"[E] BOARD STARFIGHTER"`<br>Enemy: `"[E] HIJACK ENEMY STARFIGHTER"` | Boards from parked rest (`speed = 0`, `throttle = 0`). On enemy hijack: flips `ship.faction = player.faction` while preserving `chassis_faction`, awards **`+75 SHIP HIJACKED`** score popup, and logs a kill-feed entry. |
| **2 — Nearby Allied AI (`<= 35 m` or aimed `<= 75 m`)** | Nearest alive `PilotKind::Ai` ship with `ship.faction == player.faction` within `35 m`, OR within `75 m` with `aim_dir.dot(to_ship_dir) >= 0.94` | `"[E] TAKE COMMAND OF ALLIED STARFIGHTER"` | Switches `ship.pilot = PilotKind::Player` and **preserves live flight momentum** (`velocity`, `speed`, `throttle = clamp(speed / 145.0, 0.25, 1.0)`, `rotation`, `yaw`, `pitch`, `roll`, `visual_bank`). |
| **3 — Empty Friendly Pad / Hangar Transfer** | Standing on a friendly Landing Pad (`dist <= pad.spec.radius + 4.0`) or inside a friendly Capital Cruiser hangar bay with no Priority 1–2 ship in range; nearest alive allied `PilotKind::Ai` ship in theater | `"[E] TRANSFER TO ALLIED STARFIGHTER"` | Transfers player directly into the nearest airborne allied AI starfighter's cockpit while preserving its live flight state. |

### 2.3 Hard Safety Invariant
- **NEVER board an occupied (`PilotKind::Ai`) enemy starfighter** at any distance or aim angle.

---

## 3. Verification Matrix

| Case | Assertion |
|---|---|
| Parked Friendly | Prompt `"[E] BOARD STARFIGHTER"`, boards at `<= 22 m` with `VanguardFighter` chassis |
| Parked Enemy Hijack (Ground Pad & Enemy Hangar) | Prompt `"[E] HIJACK ENEMY STARFIGHTER"`, flips `faction` to `Vanguard`, keeps `chassis_faction == Dominion` (`MeshId::DominionFighter`), emits `+75 SHIP HIJACKED` popup & kill feed entry |
| Nearby Allied AI Takeover | Prompt `"[E] TAKE COMMAND OF ALLIED STARFIGHTER"` (`<= 35 m` or aimed `<= 75 m`), preserves live `velocity`, `speed`, and non-zero `throttle` |
| Empty Friendly Pad / Hangar Transfer | Prompt `"[E] TRANSFER TO ALLIED STARFIGHTER"` when pad/hangar is empty, transfers into nearest allied AI starfighter preserving momentum |
| Occupied Enemy AI Rejection | Enemy `PilotKind::Ai` ship at `5 m` yields `None` prompt and pressing `E` keeps player on foot |
