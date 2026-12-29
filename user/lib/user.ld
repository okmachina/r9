/* User programs: text at UTZERO, then rodata, then data and bss, each
   segment starting on a page, as the kernel's ELF loader expects.  end is
   the end of the bss, where sbrk starts. */
ENTRY(_start)

PHDRS {
	text PT_LOAD FLAGS(5);		/* R+X */
	rodata PT_LOAD FLAGS(4);	/* R */
	data PT_LOAD FLAGS(6);		/* R+W */
	tls PT_TLS FLAGS(4);
}

SECTIONS {
	. = 0x10000;
	.text : { *(.text*) } :text
	. = ALIGN(4096);
	.rodata : { *(.rodata*) } :rodata
	. = ALIGN(4096);
	/* Keep the GOT file-backed before the zero-fill tail. */
	.data : { *(.data*) *(.got .got.*) } :data
	.preinit_array : { PROVIDE(__preinit_array_start = .); KEEP(*(.preinit_array*)) PROVIDE(__preinit_array_end = .); } :data
	.init_array : { PROVIDE(__init_array_start = .); KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*) .init_array)) PROVIDE(__init_array_end = .); } :data
	.tdata : { *(.tdata .tdata.* .gnu.linkonce.td.*) } :data :tls
	.tbss : { *(.tbss .tbss.* .gnu.linkonce.tb.*) *(.tcommon) } :data :tls
	.bss : { *(.bss*) *(COMMON) } :data
	PROVIDE(end = .);
	/DISCARD/ : { *(.comment) *(.note*) *(.eh_frame*) }
}
