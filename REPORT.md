# #2208: references from a symbol that has a signature

The measurements below use E's round-2 code and the corpus from `claude/cloud-report/1474-measured`. Nothing was built for (a) or (b).

## The three-file example

A target declared in `A.fsi` and `A.fs`, and used in `B.fs` as `A.limit`.

- **fcs-dump:** FCS keys B's use to the `A.fsi` declaration, not the `A.fs` one.
- **Server, cursor in `A.fs`:** it lists only `A.fs:35..40`, with or without the declaration. `B.fs` is missing, and nothing says the list is partial.
- **Server, cursor in `A.fsi`:** it refuses with `Symbol(UntrackedName, Signature)`.

So asked from the implementation, the answer is a wrong list today, not a refusal.

## Over the corpus

| Lists | Count |
|---|---|
| From a symbol with a signature | 120 |
| …of which partial | 99 |
| …leave out a use FCS keys to the signature | 74 |
| …leave out a use FCS keys to the implementation | 34 |

- All 319 signature-keyed uses are left out.
- The two partial groups overlap, so 74 + 34 > 99.

**Lists without a signature:** 91 of 5787 are partial, and together they leave out 1929 uses. The causes:
- units of measure (`1<pos>`);
- qualified union-case patterns (`Status.X`);
- a union case used as a function;
- a type named in an `.fsi`;
- `.IsX` testers.

## Shapes

**(a) Refuse wherever the target has a signature.**
- It removes all 99 wrong signature lists.
- It also loses the 21 complete ones.
- It does nothing for the 91 partial lists that have no signature.

**(b) Join the signature and implementation pair where certain.**
- This is what gets the 319 signature-keyed uses into lists, and so the only one of the two that can make signature lists complete.
- It still leaves the 34 lists that lose implementation-keyed uses for other reasons, and the 91 non-signature ones.

**Experiment: run E's spelling sweep on every non-empty list as a check.**
- It flags 188 of the 190 partial lists. The 2 it missed were `.IsX` uses, which round 2 now spells.
- It refuses 2338 of the 5696 complete non-signature lists.
- It refuses all 21 complete signature lists.
- Too costly as it stands.

## What I'd do

1. **(a) first, as a small sound change.** A partial list is a certain-implies-exact violation today. Losing 21 correct lists to stop 99 wrong ones is the right trade until (b) exists.
2. **(b) afterwards**, keyed by what FCS does: the use keys to the `.fsi` declaration whenever a signature exists. Then lift (a) for the targets (b) joins with certainty.
3. **The 91 non-signature partial lists are a separate defect.** Each cause above is its own resolver gap. I'd file them apart rather than fold them into #2208.

#2209 (the or-pattern) is untouched, as asked.
