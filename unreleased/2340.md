### DNA
- An organism's face that the habitat keeps (a grafted sapling's `face-<key>`) can now be reached from the habitat. Before, the habitat face's UIs table linked its bare address, which landed on the face's launch-token gate. Its launch token was reachable only by reading the container's state by hand (GH #2337).
  - The home screen now links the face through the habitat head's hand-in, `/organisms/<name>/face`. A browser signed in to the habitat lands on the organism's face signed in. Its sign-in column reads `the habitat's sign-in`.
  - `Commands::uis` carries the hand-in path as `hand_in` on such a face's entry.
  - A face the habitat does not keep (a directory grafted from a checkout) is still linked at its own address. Its sign-in column now says it signs in by the URL its own `hale dna head` prints.
- `hale habitat status` lists each kept face under its organism: `face    face-<key> up (…) at <its face>/; through the habitat's sign-in: <habitat face>/organisms/<name>/face`, or `down` and what starts it. The organism's launch token is never printed.

Breaking: none
