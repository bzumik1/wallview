#include <stdio.h>
#include <stdint.h>

int main(void)
{
	uint64_t count;
	uint64_t freq;
	double up = 0;
	FILE *f;

	__asm__ volatile("isb; mrs %0, cntvct_el0" : "=r"(count));
	__asm__ volatile("mrs %0, cntfrq_el0" : "=r"(freq));
	f = fopen("/proc/uptime", "r");
	if (f) {
		if (fscanf(f, "%lf", &up) != 1)
			up = 0;
		fclose(f);
	}
	printf("counter_s=%.2f uptime_s=%.2f before_kernel_s=%.2f freq=%llu\n",
	       (double)count / freq, up, (double)count / freq - up, (unsigned long long)freq);
	return 0;
}
