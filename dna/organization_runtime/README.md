# Organization launch reads

`OrganizationLaunchSource { root }` is what the Host reads to launch an
organization from its applied source: the exact admitted source request,
native candidate, application and restart handoff (`basis`), the Host's
recorded launch attempt for it, the launched child's process directory, and
whether that attempt is still in scope (the same owning Host process and the
authoritative body lease). It starts no process and acquires no lease; the
Host retains every lease write and all orchestration.

The authority read it relies on, `dna::HostAuthority` with
`dna::FENCE_MARGIN`, lives in `dna/core/host_authority.hl`, beside the
record the Host's verbs read through it (GH #2274).

The API's source-status read and the `OrganizationRuntime` association it
served are gone (GH #2274); historical launch and health facts remain in the
record.
