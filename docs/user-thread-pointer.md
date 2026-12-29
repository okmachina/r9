# Native user thread-pointer context (first slice of #143)

This is architecture-specific new glue, not a translation of a Plan 9 C
subsystem. It extends r9's existing process scheduler and register
context, following the ownership already used for FP/SIMD registers.

- A new process starts with a zero saved user thread pointer.
- AArch64 reads/writes the EL0-owned `TPIDR_EL0` register. Its kernel
  uses that register only in the fatal kernel-stack-overflow path,
  which never returns to user mode. It is not a kernel pointer.
- Dispatch restores the selected process's saved value; on return to
  the scheduler it saves the live value for resumable processes and
  clears the register while no user process is active. IRQs remain
  masked across this handoff as for the existing scheduler context.
- Ordinary rfork captures the live parent's register (not its stale
  saved slot), inheriting it into the child's independent address
  space. Neither process changes the other's saved pointer.
- Successful exec clears the live register immediately before entering
  the replacement program. A failed exec that resumes the old image
  must leave its pointer unchanged.

The Fake test checks initial state and that fork copies the live value
instead of the stale slot. The actual AArch64 boot exectest checks zero
on new image entry, failed exec preservation, inheritance, alternating
parent/child values across yields and wait, and zero after child exec.
Its boot marker is required by xtask's AArch64 smoke test in CI.

This is not an ELF PT_TLS layout or a working pthread/RFMEM
implementation. r9 still rejects RFMEM. Next slices must give shared
address-space/segment ownership coherent brk/exec/reap lifetimes,
separate thread stacks and TLS blocks, and cancellable user-word
wait/wake plus join. Other architectures must implement the
`ProcArch` thread pointer operations when they gain the process
scheduler; their current boot probes do not prove this behavior.
