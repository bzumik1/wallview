# Zigbee router test plan: joining a real Zigbee2MQTT network

Status: proposal. Nothing in this plan has been run yet; it exists so the
router mode can be proven against a production network before
`ROUTER_PROVEN` flips. See `radio-modes.md` for the current state:
the router image runs but has never joined a real network, is not shipped
in the OS, and the agent's join flow (`plugin network-steering start 0`,
up to 180 s, permit join on the coordinator) was designed with ZHA in
mind and is untested against Zigbee2MQTT.

## The test network on offer

We run a production Zigbee2MQTT network and can offer it as the test case:

- Coordinator: SONOFF iHost running a custom OS, EFR32MG21 with
  EmberZNet 8.0.2 over EZSP, channel 15, transmit power 20.
- 21 devices across a 3-floor house, 19 of them routers.
- Two NSPanel Pro 86 (Gen1) units already serve as `NSPanelP-Router`
  nodes in this network. Preserving that role is the acceptance
  criterion for any WallView pilot on either panel: without routers in
  the panels, the mesh degrades.

This gives a before/after comparison stock-vs-WallView on the same
hardware, in the same wall position, against the same coordinator.

## Safety prerequisites (before any flash)

1. Full eMMC backup of the pilot panel, read in Loader mode, hash
   verified, two copies kept. The backup contains ITEAD firmware and is
   never published.
2. No SONOFF developer mode agreement (irreversible, ends official OTA).
3. One panel only for the pilot; the second panel stays stock as the
   control and as mesh redundancy.
4. Panel work on the bench, breaker off, never mains-powered while open.
   No soldering on the normal path: BOOT button + internal micro-USB.
5. Coordinator network backup taken before the join attempt, so the
   production network can be restored independently of the panel.

## Phase 0 — stock baseline (7 days)

Record for both stock `NSPanelP-Router` nodes, from Zigbee2MQTT:

- LQI to coordinator and to nearest neighbours, sampled hourly.
- Route table entries through each panel (which devices route via it).
- Child devices adopted by each panel, if any.
- Rejoin/drop events in the Z2M log.
- End-device latency for devices that depend on the panel's route
  (command round-trip), a few samples per day.

## Phase 1 — pilot join

1. Bring up WallView on the pilot panel following the bring-up guide
   (legacy layout, Android kept on eMMC).
2. Flash the router radio image through the documented UART procedure.
3. Open permit join in Zigbee2MQTT; run the agent join flow.
4. Record: time to join, channel/PAN/node id assigned, interview result
   in Z2M, device definition Z2M assigns, LQI at join.
5. Confirm the panel appears as a router (not end device) and that
   routes start using it.

Failure handling: if join fails, capture agent logs and Z2M log with
timestamps, restore stock from backup, and report — a failed join with
logs is a useful result, not a blocked one.

## Phase 2 — stability (7 days)

Same metrics as Phase 0, same sampling, for the WallView panel:

- LQI trend vs stock baseline in the same position.
- Routes through the panel; child devices adopted.
- Drops/rejoins; router-guard restart counter behaviour.
- Dependent end-device command latency vs baseline.
- Any Z2M errors mentioning the panel's IEEE address.

## Phase 3 — recovery drills

- Power cycle at the breaker: panel rejoins unaided, routes recover,
  time to full routing recorded.
- Coordinator restart: panel survives and re-establishes routes.
- WallView OTA update and rollback: router role survives both.
- Radio mode switch away and back (router → coordinator image →
  router): join state behaviour documented either way.

## Acceptance criteria (proposed)

`ROUTER_PROVEN=true` is justified when, on this network:

1. Join succeeds through the documented flow without manual radio
   surgery, in under the 180 s steering window.
2. 7 days of routing with zero unexplained drops/rejoins.
3. LQI within noise of the stock baseline in the same position.
4. At least one route or child device actually uses the panel, or
   route availability is demonstrably equivalent to stock.
5. Power cycle and coordinator restart recover without intervention.
6. OTA rollback does not lose the router role or the network join.

## Reporting

Results go into `test-log.md` with dates, firmware versions (OS, radio
image, EmberZNet), and raw metric summaries. Negative results are
reported the same way.

## Open questions for maintainers

- Is a Z2M-specific join path needed, or is network-steering expected
  to be coordinator-agnostic?
- Should the router image ship in the OS behind the existing preview
  flag once a real-network join is proven, or stay opt-in until
  stability data exists?
- Preferred log format for join failures to make them actionable.
