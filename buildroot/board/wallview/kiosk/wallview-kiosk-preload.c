#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <sched.h>

typedef int (*setschedparam_function)(pthread_t, int, const struct sched_param *);

int pthread_setschedparam(pthread_t thread, int policy, const struct sched_param *param)
{
	setschedparam_function next;

	if (policy == SCHED_BATCH && param->sched_priority == 0)
		return 0;
	next = (setschedparam_function)dlsym(RTLD_NEXT, "pthread_setschedparam");
	if (next == NULL)
		return ENOSYS;
	return next(thread, policy, param);
}
