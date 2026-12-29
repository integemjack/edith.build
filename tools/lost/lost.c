// 假装显卡掉线的 Vulkan 层：LOST 指的文件里的数一变大，这时已有的设备就全没了，之后新要的是好的。Linux 上试掉线用（tools/ruin_steps.py）
// 编：cc -shared -fPIC -o liblost.so lost.c；用：VK_LAYER_PATH=这个目录 VK_INSTANCE_LAYERS=VK_LAYER_EDITH_lost LOST=文件
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vulkan/vulkan.h>
#include <vulkan/vk_layer.h>

typedef struct {
    void *key; // 设备和它的队列开头都指着同一张表
    VkDevice device;
    PFN_vkGetDeviceProcAddr next;
    int born, told;
} One;
static One all[256];
static int count;
static PFN_vkGetInstanceProcAddr next_instance;

static int now(void) {
    int n = 0;
    FILE *f = getenv("LOST") ? fopen(getenv("LOST"), "r") : NULL;
    if (f) {
        if (fscanf(f, "%d", &n) != 1) n = 0;
        fclose(f);
    }
    return n;
}

static One *of(void *handle) {
    for (int i = count - 1; i >= 0; i--)
        if (all[i].key == *(void **)handle) return &all[i];
    abort();
}

static int lost(One *o) {
    if (now() <= o->born) return 0;
    if (!o->told++) fprintf(stderr, "把显卡设备收走\n");
    return 1;
}

#define WRAP(name, handle, params, args)                                      \
    static VKAPI_ATTR VkResult VKAPI_CALL my_##name params {                  \
        One *o = of((void *)handle);                                          \
        if (lost(o)) return VK_ERROR_DEVICE_LOST;                             \
        return ((PFN_##name)o->next(o->device, #name)) args;                  \
    }
WRAP(vkQueueSubmit, q, (VkQueue q, uint32_t n, const VkSubmitInfo *s, VkFence f), (q, n, s, f))
WRAP(vkQueueWaitIdle, q, (VkQueue q), (q))
WRAP(vkQueuePresentKHR, q, (VkQueue q, const VkPresentInfoKHR *p), (q, p))
WRAP(vkDeviceWaitIdle, d, (VkDevice d), (d))
WRAP(vkWaitForFences, d, (VkDevice d, uint32_t n, const VkFence *f, VkBool32 a, uint64_t t), (d, n, f, a, t))
WRAP(vkGetFenceStatus, d, (VkDevice d, VkFence f), (d, f))
WRAP(vkWaitSemaphores, d, (VkDevice d, const VkSemaphoreWaitInfo *i, uint64_t t), (d, i, t))
WRAP(vkWaitSemaphoresKHR, d, (VkDevice d, const VkSemaphoreWaitInfo *i, uint64_t t), (d, i, t))
WRAP(vkGetSemaphoreCounterValue, d, (VkDevice d, VkSemaphore s, uint64_t *v), (d, s, v))
WRAP(vkGetSemaphoreCounterValueKHR, d, (VkDevice d, VkSemaphore s, uint64_t *v), (d, s, v))
WRAP(vkAcquireNextImageKHR, d, (VkDevice d, VkSwapchainKHR c, uint64_t t, VkSemaphore s, VkFence f, uint32_t *i), (d, c, t, s, f, i))
WRAP(vkCreateSwapchainKHR, d, (VkDevice d, const VkSwapchainCreateInfoKHR *i, const VkAllocationCallbacks *a, VkSwapchainKHR *c), (d, i, a, c))

static VKAPI_ATTR VkResult VKAPI_CALL my_vkCreateInstance(const VkInstanceCreateInfo *info, const VkAllocationCallbacks *a, VkInstance *made) {
    VkLayerInstanceCreateInfo *l = (void *)info->pNext;
    while (l && !(l->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO && l->function == VK_LAYER_LINK_INFO)) l = (void *)l->pNext;
    if (!l) return VK_ERROR_INITIALIZATION_FAILED;
    next_instance = l->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    l->u.pLayerInfo = l->u.pLayerInfo->pNext;
    return ((PFN_vkCreateInstance)next_instance(NULL, "vkCreateInstance"))(info, a, made);
}

static VKAPI_ATTR VkResult VKAPI_CALL my_vkCreateDevice(VkPhysicalDevice p, const VkDeviceCreateInfo *info, const VkAllocationCallbacks *a, VkDevice *made) {
    VkLayerDeviceCreateInfo *l = (void *)info->pNext;
    while (l && !(l->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO && l->function == VK_LAYER_LINK_INFO)) l = (void *)l->pNext;
    if (!l || count == 256) return VK_ERROR_INITIALIZATION_FAILED;
    PFN_vkGetInstanceProcAddr up = l->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    PFN_vkGetDeviceProcAddr next = l->u.pLayerInfo->pfnNextGetDeviceProcAddr;
    l->u.pLayerInfo = l->u.pLayerInfo->pNext;
    VkResult r = ((PFN_vkCreateDevice)up(NULL, "vkCreateDevice"))(p, info, a, made);
    if (r == VK_SUCCESS) all[count++] = (One){*(void **)*made, *made, next, now(), 0};
    return r;
}

VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL lost_device(VkDevice d, const char *name);
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL lost_instance(VkInstance i, const char *name);

static PFN_vkVoidFunction mine(const char *name) {
#define IS(f) if (!strcmp(name, #f)) return (PFN_vkVoidFunction)my_##f;
    IS(vkQueueSubmit) IS(vkQueueWaitIdle) IS(vkQueuePresentKHR) IS(vkDeviceWaitIdle) IS(vkWaitForFences) IS(vkGetFenceStatus) IS(vkWaitSemaphores)
    IS(vkWaitSemaphoresKHR) IS(vkGetSemaphoreCounterValue) IS(vkGetSemaphoreCounterValueKHR) IS(vkAcquireNextImageKHR) IS(vkCreateSwapchainKHR)
    if (!strcmp(name, "vkGetDeviceProcAddr")) return (PFN_vkVoidFunction)lost_device;
    return NULL;
}

VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL lost_device(VkDevice d, const char *name) {
    PFN_vkVoidFunction f = of((void *)d)->next(d, name);
    return f && mine(name) ? mine(name) : f;
}

VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL lost_instance(VkInstance i, const char *name) {
    IS(vkCreateInstance) IS(vkCreateDevice)
    if (!strcmp(name, "vkGetInstanceProcAddr")) return (PFN_vkVoidFunction)lost_instance;
    if (mine(name)) return mine(name);
    return next_instance ? next_instance(i, name) : NULL;
}

VKAPI_ATTR VkResult VKAPI_CALL vkNegotiateLoaderLayerInterfaceVersion(VkNegotiateLayerInterface *v) {
    v->loaderLayerInterfaceVersion = 2;
    v->pfnGetInstanceProcAddr = lost_instance;
    v->pfnGetDeviceProcAddr = lost_device;
    v->pfnGetPhysicalDeviceProcAddr = NULL;
    return VK_SUCCESS;
}
