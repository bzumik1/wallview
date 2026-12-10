	.text
	.globl	_start
_start:
	b	start
	.long	0
	.quad	0
	.quad	0x200000
	.quad	0xa
	.quad	0
	.quad	0
	.quad	0
	.ascii	"ARMd"
	.long	0
start:
	mov	w9, #0xffff0000
	mov	x10, #0xff2b0000
	movk	x10, #0x0200
	str	w9, [x10, #0x00]
	str	w9, [x10, #0x04]
	str	w9, [x10, #0x08]
	str	w9, [x10, #0x0c]
	str	w9, [x10, #0x10]
	str	w9, [x10, #0x14]
	str	w9, [x10, #0x18]
	str	w9, [x10, #0x1c]
	str	w9, [x10, #0x20]
	str	w9, [x10, #0x24]
	str	w9, [x10, #0x28]
	str	w9, [x10, #0x2c]
	str	w9, [x10, #0x30]
	str	w9, [x10, #0x34]
	str	w9, [x10, #0x38]
	str	w9, [x10, #0x3c]
	str	w9, [x10, #0x40]
	str	w9, [x10, #0x44]
	movk	x10, #0xc080
	str	w9, [x10, #0x00]
	str	w9, [x10, #0x04]
	mov	x11, #0x00800000
	dsb	sy
	isb
	br	x11
