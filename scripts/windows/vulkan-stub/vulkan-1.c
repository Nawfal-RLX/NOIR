/*
 * NOIR's stand-in for vulkan-1.dll.
 *
 * libmpv's Windows build links the Vulkan loader (vulkan-1.dll) directly, and that file is installed
 * by a graphics driver. A computer without one (a virtual machine, a machine with a bare display
 * driver) cannot load libmpv at all: Windows refuses with "vulkan-1.dll was not found".
 *
 * NOIR draws video in software through libmpv's render API and never asks for Vulkan, so all it
 * needs is for libmpv to *load*. This library exports the ten functions libmpv imports and answers
 * every one of them with "no Vulkan here" (vkGetInstanceProcAddr returns NULL, so libmpv's own
 * Vulkan code stops at its first step and carries on without it).
 *
 * It is NOT a Vulkan implementation and NOT the Khronos loader. NOIR puts its folder on the DLL
 * search path only when the system has no vulkan-1.dll of its own (see src/playback/ffi.rs), so it
 * never replaces a real driver's loader.
 *
 * Build (see build.sh): x86_64-w64-mingw32-gcc -shared -nostdlib -Wl,--entry=DllMain vulkan-1.c
 */
#include <stddef.h>
#include <stdint.h>

#define VKAPI __declspec(dllexport)
#define VK_ERROR_INITIALIZATION_FAILED (-3)

typedef int32_t VkResult;
typedef void *VkHandle;

VKAPI void *vkGetInstanceProcAddr(VkHandle instance, const char *name)
{
    (void)instance;
    (void)name;
    return NULL;
}

VKAPI VkResult vkEnumeratePhysicalDevices(VkHandle instance, uint32_t *count, VkHandle *devices)
{
    (void)instance;
    (void)devices;
    if (count)
        *count = 0;
    return VK_ERROR_INITIALIZATION_FAILED;
}

VKAPI void vkGetPhysicalDeviceProperties(VkHandle device, void *properties)
{
    (void)device;
    (void)properties;
}

VKAPI void vkGetPhysicalDeviceProperties2(VkHandle device, void *properties)
{
    (void)device;
    (void)properties;
}

VKAPI void vkGetPhysicalDeviceQueueFamilyProperties2(VkHandle device, uint32_t *count, void *properties)
{
    (void)device;
    (void)properties;
    if (count)
        *count = 0;
}

VKAPI VkResult vkCreateDisplayPlaneSurfaceKHR(VkHandle instance, const void *info, const void *allocator, VkHandle *surface)
{
    (void)instance;
    (void)info;
    (void)allocator;
    if (surface)
        *surface = NULL;
    return VK_ERROR_INITIALIZATION_FAILED;
}

VKAPI VkResult vkGetDisplayModePropertiesKHR(VkHandle device, VkHandle display, uint32_t *count, void *properties)
{
    (void)device;
    (void)display;
    (void)properties;
    if (count)
        *count = 0;
    return VK_ERROR_INITIALIZATION_FAILED;
}

VKAPI VkResult vkGetDisplayPlaneSupportedDisplaysKHR(VkHandle device, uint32_t plane, uint32_t *count, VkHandle *displays)
{
    (void)device;
    (void)plane;
    (void)displays;
    if (count)
        *count = 0;
    return VK_ERROR_INITIALIZATION_FAILED;
}

VKAPI VkResult vkGetPhysicalDeviceDisplayPlanePropertiesKHR(VkHandle device, uint32_t *count, void *properties)
{
    (void)device;
    (void)properties;
    if (count)
        *count = 0;
    return VK_ERROR_INITIALIZATION_FAILED;
}

VKAPI VkResult vkGetPhysicalDeviceDisplayPropertiesKHR(VkHandle device, uint32_t *count, void *properties)
{
    (void)device;
    (void)properties;
    if (count)
        *count = 0;
    return VK_ERROR_INITIALIZATION_FAILED;
}

/* The entry point of a DLL that wants nothing from the C runtime. */
int __stdcall DllMain(void *instance, unsigned long reason, void *reserved)
{
    (void)instance;
    (void)reason;
    (void)reserved;
    return 1;
}
