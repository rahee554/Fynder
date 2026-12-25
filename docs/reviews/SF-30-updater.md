# SF-30: security review of the updater

Two rounds by reading the code, 2026-12-25: 487f274, then the fixes in 09c3ed4. The reviewer built and ran nothing. Result: 0.2.0 may be released.

| Finding | State |
|---|---|
| M1 (high) an update by itself could end a copy, move or delete started from Fynder | Closed: such work and its windows are noticed, and the update waits |
| M2 (medium) a check that ended during an installation could start a second one | Closed, with tests |
| M3 (medium) a link could be turned between checking Setup and starting it | Closed: started from the real path of the held file |
| M4 (medium) a Fynder run as administrator installed updates without a question | Closed: it only offers them |
| M5 (medium) a portable copy did not come back when the new program could not start | Closed: the old program comes back |
| L1 the new program was not flushed before it took the name | Closed |
| L2 the tray process loaded the network library | Closed: loaded late, from System32 only |
| L4, L5 a lost download, no free thread | Closed |
| L9 token kept in the release build | Closed |
| Second round: a waiting restart could be held up by a check that is due | Closed after the review |

## Accepted
- L3: `tar.exe` may not open a portable folder with characters outside the code page of the system. The update then fails and is offered again. Not tested.
- L6: a version found while the switch is turned off is still announced once.
- L7: metered connections are not recognised. A version is at most 64 MiB.
- L8: the update test is a manual gate before a tag, not part of the release workflow.
- A version that crashes within its first minute can not update itself again. Testing before the tag is the only protection.
