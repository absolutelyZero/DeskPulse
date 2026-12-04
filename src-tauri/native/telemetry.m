#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <IOKit/IOKitLib.h>
#import <SystemConfiguration/SystemConfiguration.h>
#include <math.h>
#include <stdint.h>
#include <sys/sysctl.h>

typedef struct {
    int thermal, memory_pressure, gpu_count, fan_count, battery_cycles;
    double gpu_usage, gpu_temperature, battery_health, adapter_watts;
    double fans[8];
    char interface[32];
    char model[64];
} DLSensors;

static NSDictionary *properties(io_registry_entry_t entry) {
    CFMutableDictionaryRef result = NULL;
    if (IORegistryEntryCreateCFProperties(entry, &result, kCFAllocatorDefault, 0) != KERN_SUCCESS) return nil;
    return CFBridgingRelease(result);
}

static double number(NSDictionary *source, NSString *key) {
    id value = source[key];
    return [value isKindOfClass:NSNumber.class] ? [value doubleValue] : -1;
}

typedef struct {
    uint32_t key;
    struct { uint8_t major, minor, build, reserved; uint16_t release; } version;
    struct { uint16_t version, length; uint32_t cpu, gpu, memory; } limits;
    struct { uint32_t size, type; uint8_t attributes; } info;
    uint8_t result, status, command;
    uint32_t data;
    uint8_t bytes[32];
} DLStatusSMC;

_Static_assert(sizeof(DLStatusSMC) == 80, "AppleSMC payload must be 80 bytes");

static uint32_t fourcc(const char bytes[4]) {
    return ((uint32_t)(uint8_t)bytes[0] << 24) | ((uint32_t)(uint8_t)bytes[1] << 16)
         | ((uint32_t)(uint8_t)bytes[2] << 8) | (uint8_t)bytes[3];
}

// AppleSMC's read-key commands. Only fan count and actual RPM keys are queried.
static double smc_read(io_connect_t connection, const char key[4]) {
    DLStatusSMC input = {0}, output = {0};
    input.key = fourcc(key);
    input.command = 9;
    size_t length = sizeof(output);
    if (IOConnectCallStructMethod(connection, 2, &input, sizeof(input), &output, &length) != KERN_SUCCESS ||
        output.result || !output.info.size || output.info.size > sizeof(output.bytes)) return -1;
    input.info.size = output.info.size;
    const uint32_t type = output.info.type;
    input.command = 5;
    length = sizeof(output);
    if (IOConnectCallStructMethod(connection, 2, &input, sizeof(input), &output, &length) != KERN_SUCCESS || output.result) return -1;
    if (type == fourcc("ui8 ") && input.info.size >= 1) return output.bytes[0];
    if (type == fourcc("fpe2") && input.info.size >= 2) return (output.bytes[0] * 256 + output.bytes[1]) / 4.0;
    if (type == fourcc("flt ") && input.info.size >= sizeof(float)) {
        float reading = 0;
        memcpy(&reading, output.bytes, sizeof(reading));
        if (isfinite(reading) && reading >= 0) return reading;
    }
    return -1;
}

void dl_read_sensors(DLSensors *out) {
    @autoreleasepool {
        out->thermal = (int)NSProcessInfo.processInfo.thermalState;
        out->memory_pressure = -1;
        out->gpu_count = 0;
        out->gpu_usage = out->gpu_temperature = -1;
        out->fan_count = out->battery_cycles = -1;
        out->battery_health = out->adapter_watts = -1;
        out->interface[0] = out->model[0] = '\0';
        for (int i = 0; i < 8; i++) out->fans[i] = -1;

        int pressure = 0;
        size_t pressure_size = sizeof(pressure);
        if (!sysctlbyname("kern.memorystatus_vm_pressure_level", &pressure, &pressure_size, NULL, 0)) {
            out->memory_pressure = pressure;
        }
        size_t model_size = sizeof(out->model);
        if (sysctlbyname("hw.model", out->model, &model_size, NULL, 0)) out->model[0] = '\0';
        out->model[sizeof(out->model) - 1] = '\0';

        CFPropertyListRef ipv4 = SCDynamicStoreCopyValue(NULL, CFSTR("State:/Network/Global/IPv4"));
        CFPropertyListRef ipv6 = SCDynamicStoreCopyValue(NULL, CFSTR("State:/Network/Global/IPv6"));
        NSDictionary *ipv4Dictionary = CFBridgingRelease(ipv4);
        NSDictionary *ipv6Dictionary = CFBridgingRelease(ipv6);
        id interface = ipv4Dictionary[@"PrimaryInterface"] ?: ipv6Dictionary[@"PrimaryInterface"];
        if ([interface isKindOfClass:NSString.class]) {
            [interface getCString:out->interface maxLength:sizeof(out->interface) encoding:NSUTF8StringEncoding];
        }

        io_iterator_t iterator = IO_OBJECT_NULL;
        if (IOServiceGetMatchingServices(kIOMasterPortDefault, IOServiceMatching("IOAccelerator"), &iterator) == KERN_SUCCESS) {
            io_registry_entry_t entry;
            while ((entry = IOIteratorNext(iterator))) {
                NSDictionary *info = properties(entry);
                IOObjectRelease(entry);
                id stats = info[@"PerformanceStatistics"];
                if (![stats isKindOfClass:NSDictionary.class]) continue;
                out->gpu_count++;
                for (NSString *key in @[@"Device Utilization %", @"GPU Activity(%)", @"GPU Core Utilization"]) {
                    double usage = number(stats, key);
                    if (usage >= 0 && usage <= 100) {
                        out->gpu_usage = fmax(out->gpu_usage, usage);
                        break;
                    }
                }
                double temp = number(stats, @"Temperature(C)");
                if (temp > 0 && temp < 130) out->gpu_temperature = fmax(out->gpu_temperature, temp);
            }
            IOObjectRelease(iterator);
        }

        io_service_t battery = IOServiceGetMatchingService(kIOMasterPortDefault, IOServiceMatching("AppleSmartBattery"));
        if (battery) {
            NSDictionary *info = properties(battery);
            IOObjectRelease(battery);
            out->battery_cycles = (int)number(info, @"CycleCount");
            double capacity = number(info, @"AppleRawMaxCapacity");
            if (capacity < 0) capacity = number(info, @"MaxCapacity");
            const double design = number(info, @"DesignCapacity");
            if (capacity > 100 && design > 100) out->battery_health = fmin(100, 100 * capacity / design);
            if ([info[@"ExternalConnected"] boolValue] && [info[@"AdapterDetails"] isKindOfClass:NSDictionary.class]) {
                const double watts = number(info[@"AdapterDetails"], @"Watts");
                if (watts > 0) out->adapter_watts = watts;
            }
        }

        io_service_t smc = IOServiceGetMatchingService(kIOMasterPortDefault, IOServiceMatching("AppleSMC"));
        if (smc) {
            io_connect_t connection = IO_OBJECT_NULL;
            if (IOServiceOpen(smc, mach_task_self(), 0, &connection) == KERN_SUCCESS) {
                const double count = smc_read(connection, "FNum");
                if (count >= 0 && count <= 16 && count == floor(count)) {
                    out->fan_count = (int)count;
                    for (int i = 0; i < out->fan_count && i < 8; i++) {
                        char key[] = {'F', (char)('0' + i), 'A', 'c'};
                        const double rpm = smc_read(connection, key);
                        if (rpm >= 0 && rpm <= 30000) out->fans[i] = rpm;
                    }
                }
                IOServiceClose(connection);
            }
            IOObjectRelease(smc);
        }
    }
}

void dl_set_dock_icon(const unsigned char *bytes, size_t length) {
    @autoreleasepool {
        NSData *data = [NSData dataWithBytes:bytes length:length];
        NSImage *icon = [[NSImage alloc] initWithData:data];
        if (icon != nil) {
            NSApp.applicationIconImage = icon;
        }
    }
}
