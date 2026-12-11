-- HaleCore: the model a Hale program's claims are judged over, the
-- claims as an inductive syntax with a denotation into `Prop`, the
-- certificates the compiler emits, and the checker whose soundness is
-- proved here once (spec/verification.md § Claims as theorems, F.69).
--
-- Only `check` is ever evaluated by a generated package (by `decide`);
-- everything the kernel then accepts about the program follows from
-- `check_sound`.
import HaleCore.Version
import HaleCore.Sys
import HaleCore.Temporal
import HaleCore.Progress
import HaleCore.Model
import HaleCore.Claim
import HaleCore.Check
import HaleCore.Slice
import HaleCore.Lower
import HaleCore.Derive
import HaleCore.Semantics
