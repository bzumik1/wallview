# Restart and write requests

The agent admits one panel restart, OS install, Previous version switch, radio write or network trial at a time. It reserves the operation before downloading, handing a radio job to its worker or forwarding an upload request on the recovery bridge. A busy request ends immediately. Nothing runs later without another request.

The diagnostic text sensor **Operation refusal** and the nullable top-level `operation_refusal` string on `ui.sock` carry the latest reason. The next accepted request clears it. A successful restart command keeps the reservation until the agent exits. Only the OS change that recorded its pending operation can initiate its planned restart.

A fresh agent checks persistent storage, pending OS and radio records, network trial state, the supervisor hold and RAUC on the system bus before admitting work. A bus error leaves writes and restarts blocked until a fresh request can verify the installer. A radio flash record does not refuse a restart, an OS install or Previous version, and radio recovery itself can proceed with it. Only a network trial waits until the record is gone. Health recovery and the watchdog remain independent.

## Recovering a pending OS change

A lost installer reply can leave a completed write waiting for its first trial boot. A failed restart command after a slot change also leaves the change pending. In both cases **Last update detail** says that the version starts at the next restart. Press **Restart** to start it. The agent keeps the pending record through the restart and reports the outcome under the same id. It never restarts on its own for a change it lost track of.

The agent accepts **Restart** with a pending change only when all of the following hold. It checks them again on each request.

- RAUC reports `Operation` as `idle`.
- `wallview-state status` shows a valid record with the intended target primary and on trial.
- The booted slot is not on trial itself.

OS installs and Previous version stay refused until the outcome is known. Restart is refused too while RAUC is busy or cannot be reached, and while the state record is missing, invalid or shows any other slot state. Leave the panel running then and check **Last update detail**. The agent keeps reading the state, and a new request is judged by what it finds.

If the agent died during a Previous version switch, its supervisor hold can still refuse the restart for up to 15 minutes. Press **Restart** again after that.

## Recovering a radio flash

A flash runs inside the agent, so it ends with the agent process. A running flash refuses every other operation through its reservation and holds supervisor reboots. The record in `/data/wallview/radio-flash` only says that a flash did not finish. It does not refuse a restart, an OS install or Previous version, even if the radio is silent or the record is invalid or unreadable, and it stays in place through them. Only a network trial stays refused until the record is gone.

Check **Radio status**. For an interrupted flash with a valid record, follow its instructions to resume with **Apply radio mode**. The agent also resumes by itself at start when the radio waits in its bootloader. If that is refused, **Radio last error** shows the reason. Press **Apply radio mode** once the reason is gone.

If the record is invalid or unreadable, select the mode that matches the running firmware and press **Apply radio mode**. This request probes the radio again without uploading firmware. A silent radio, a bootloader or incompatible firmware cannot pass verification. **Radio status** keeps asking for this until the agent verifies the running application and durably removes the record.

If removal fails, check **Radio last error** and correct the storage problem over SSH. Retry **Apply radio mode** even if the file is already gone, because the directory sync may have failed. Never delete an active flash record to bypass recovery.

## Network trial contract

The network owner calls `crate::operation::reserve_network()` before staging any candidate. The call acquires the shared reservation and writes `/data/wallview/network-pending` durably before returning. It records the eight-character boot id, a space and whole seconds of boot uptime at admission. A failure means no trial may start.

Keep the returned reservation through verification and commit or restoration of the previous network. Call `finish_network()` only when that work has ended safely. It removes the marker durably and consumes the reservation. Dropping the reservation without finishing leaves the marker for recovery. A live reservation has no timeout.

After a process restart the marker blocks new work for at most 300 seconds from admission in the same boot. A different boot or expiry retires the marker on the next request. The network owner must restore or verify the candidate within that window and reconcile on startup before starting another trial. The marker contains no network settings. An unreadable or malformed marker requires intervention. From a maintenance SSH session, verify that no trial is running and that the working network is restored, then remove only the stale `network-pending` entry and sync the directory. Retry explicitly. This contract provides the admission hook for the network owner. Existing network setup does not yet stage trials.

## Maintenance and development

Direct shell commands bypass the in-process reservation. Before manual writes, check the operation and pending records, exclude new requests by stopping the agent after it is idle, take the supervisor hold for the write and release it after verification. Restore the agent when the work is complete. Never interrupt a running writer to clear a refusal. Emergency recovery is independent.

MQTT starts only on a Dev image with a configuration file. A restart requires exactly `PRESS` on a fresh delivery. The agent discards deliveries marked retained or duplicate and does not log the payload.
