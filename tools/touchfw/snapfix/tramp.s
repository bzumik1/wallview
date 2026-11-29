.syntax unified
.thumb
.text
tramp:
    ldrh r6,[r1,#0]
    ldrh r7,[r1,#2]
    orrs r6,r7
    lsrs r6,r6,#5
    bne 1f
    ldrh r6,[r0,#14]
    ldrh r7,[r0,#16]
    adds r7,r6,r7
    cmp r7,r4
    bcc 1f
    lsrs r7,r7,#15
    bne 1f
    strh r6,[r1,#0]
    ldrh r6,[r0,#16]
    strh r6,[r1,#2]
1:  movs r7,#14
    ldrh r6,[r1,#0]
    bx lr
