// SPDX-License-Identifier: GPL-2.0
#include <linux/module.h>
#include <linux/kernel.h>
#include <linux/wmi.h>
#include <linux/acpi.h>
#include <linux/dmi.h>
#include <linux/slab.h>
#include <linux/unaligned.h>
#include <linux/byteorder/generic.h>
#include <linux/hwmon.h>
#include <linux/mutex.h>
#include <linux/err.h>
#include <linux/leds.h>
#include <linux/led-class-multicolor.h>
#include <linux/delay.h>
#include <linux/sysfs.h>
#include <linux/device.h>
#include <linux/string.h>
#include <linux/jiffies.h>
#include <linux/platform_profile.h>
#include <linux/devm-helpers.h>
#include <linux/workqueue.h>
#include <linux/spinlock.h>
#include <linux/debugfs.h>
#include <linux/seq_file.h>
#include <dt-bindings/leds/common.h>

#define DRIVER_NAME "monster_abra"

#define UNIWILL_GUID "ABBC0F6F-8EA1-11D1-00A0-C90629100000"
#define UNIWILL_EVENT_GUID "ABBC0F72-8EA1-11D1-00A0-C90629100000"
#define UNIWILL_GET_SET_ULONG 0x04

/* Sensors */
#define EC_CPU_TEMP       0x043E
#define EC_GPU_TEMP       0x044F

#define EC_FAN1_RPM_HI    0x0464
#define EC_FAN1_RPM_LO    0x0465
#define EC_FAN2_RPM_HI    0x046C
#define EC_FAN2_RPM_LO    0x046D

/*
 * Each WMI EC access costs tens of milliseconds of AML + EC handshaking,
 * so hwmon values are cached per sensor. 0 disables the cache.
 */
static unsigned int sensor_cache_ms = 1000;
module_param(sensor_cache_ms, uint, 0644);
MODULE_PARM_DESC(sensor_cache_ms,
                 "hwmon sensor cache lifetime in ms (0 = always read EC)");

enum monster_sensor {
    MONSTER_SENSOR_CPU_TEMP,
    MONSTER_SENSOR_GPU_TEMP,
    MONSTER_SENSOR_FAN1,
    MONSTER_SENSOR_FAN2,
    MONSTER_SENSOR_COUNT,
};

struct monster_sensor_cache {
    long value;
    unsigned long updated;
    bool valid;
};

/* RGB capability / stored color */
#define EC_SUPPORT_2      0x0766
#define EC_RGB_TRIGGER    0x0767
#define EC_RGB_RED        0x0769
#define EC_RGB_GREEN      0x076A
#define EC_RGB_BLUE       0x076B
#define EC_RGB_BREATH     0x07C5

#define RGB_SUPPORT_BIT   BIT(2)
#define RGB_APPLY_BIT     BIT(5)
#define RGB_RAINBOW_BIT   BIT(7)
#define RGB_BASE_MAX      50

/* Effective RGB / keyboard brightness */
#define EC_KBD_MAX        0x1801
#define EC_KBD_RED        0x1803
#define EC_KBD_GREEN      0x1805
#define EC_KBD_BLUE       0x1808

struct uniwill_method_buffer {
    __le16 address;
    __le16 data;
    __le16 operation;
    __le16 reserved;
} __packed;

struct monster_abra_data {
    struct wmi_device *wdev;
    struct mutex lock;

    /*
     * hwmon value cache. Taken before data->lock (never the other way
     * around), so a cache refresh may call monster_ec_read().
     */
    struct mutex cache_lock;
    struct monster_sensor_cache sensor_cache[MONSTER_SENSOR_COUNT];

    struct led_classdev_mc mc_cdev;
    struct mc_subled subleds[3];

    u8 base_r;
    u8 base_g;
    u8 base_b;

    bool base_dirty;
    bool kbd_led_registered;

    /*
     * platform_profile: the fan button flips the EC mode on its own without
     * sending an event, so the mode bits are polled to notify userspace.
     */
    struct device *ppdev;
    struct delayed_work profile_work;
    u8 profile_bits;

    /*
     * Last mode bits (EC 0x0751 & 0xB0) read from the EC, so odm_profile can
     * be served from memory: the OSD, fan-curve and the panel widget all poll
     * it, and every EC read costs ~60 ms of AML plus EC interrupts.
     */
    spinlock_t mode_lock;
    unsigned long mode_seen;
    u8 mode_bits;
    bool mode_valid;


    /*
     * Production control state.
     * 0 = auto
     * 1 = manual
     * 2 = max
     */
    u8 fan_control_mode;
    u8 fan1_manual;
    u8 fan2_manual;

    /*
     * Serializes high-level read/modify/write control operations.
     * data->lock is reserved for the low-level WMI EC transport.
     */
    struct mutex control_lock;
};

/* -------------------------------------------------------------------------- */
/* EC ACCESS                                                                  */
/* -------------------------------------------------------------------------- */

static int __monster_ec_read(struct monster_abra_data *data,
                             u16 reg, u8 *value)
{
    struct uniwill_method_buffer input = {
        .address   = cpu_to_le16(reg),
        .data      = cpu_to_le16(0),
        .operation = cpu_to_le16(0x0100),
        .reserved  = cpu_to_le16(0),
    };

    struct acpi_buffer in = {
        .length = sizeof(input),
        .pointer = &input,
    };

    struct acpi_buffer out = {
        .length = ACPI_ALLOCATE_BUFFER,
        .pointer = NULL,
    };

    union acpi_object *obj;
    acpi_status status;
    u32 result;
    int ret = 0;

    status = wmidev_evaluate_method(
        data->wdev,
        0,
        UNIWILL_GET_SET_ULONG,
        &in,
        &out
    );

    if (ACPI_FAILURE(status))
        return -EIO;

    obj = out.pointer;

    if (!obj)
        return -ENODATA;

    if (obj->type != ACPI_TYPE_BUFFER) {
        ret = -ENOMSG;
        goto out_free;
    }

    if (obj->buffer.length < sizeof(result)) {
        ret = -EPROTO;
        goto out_free;
    }

    result = get_unaligned_le32(obj->buffer.pointer);

    if (result == 0xFEFEFEFE) {
        ret = -ENXIO;
        goto out_free;
    }

    *value = result & 0xff;

out_free:
    kfree(obj);
    return ret;
}

static int __monster_ec_write(struct monster_abra_data *data,
                              u16 reg, u8 value)
{
    struct uniwill_method_buffer input = {
        .address   = cpu_to_le16(reg),
        .data      = cpu_to_le16(value),
        .operation = cpu_to_le16(0x0000),
        .reserved  = cpu_to_le16(0),
    };

    struct acpi_buffer in = {
        .length = sizeof(input),
        .pointer = &input,
    };

    struct acpi_buffer out = {
        .length = ACPI_ALLOCATE_BUFFER,
        .pointer = NULL,
    };

    acpi_status status;

    status = wmidev_evaluate_method(
        data->wdev,
        0,
        UNIWILL_GET_SET_ULONG,
        &in,
        &out
    );

    kfree(out.pointer);

    return ACPI_FAILURE(status) ? -EIO : 0;
}

static int monster_ec_read(struct monster_abra_data *data,
                           u16 reg, u8 *value)
{
    int ret;

    mutex_lock(&data->lock);
    ret = __monster_ec_read(data, reg, value);
    mutex_unlock(&data->lock);

    return ret;
}

/* -------------------------------------------------------------------------- */
/* HWMON                                                                      */
/* -------------------------------------------------------------------------- */

static int monster_read_fan(struct monster_abra_data *data,
                            u16 reg_hi, u16 reg_lo,
                            long *rpm)
{
    u8 hi, lo;
    int ret;

    mutex_lock(&data->lock);

    ret = __monster_ec_read(data, reg_hi, &hi);
    if (ret)
        goto out;

    ret = __monster_ec_read(data, reg_lo, &lo);
    if (ret)
        goto out;

    *rpm = ((u16)hi << 8) | lo;

out:
    mutex_unlock(&data->lock);
    return ret;
}

static umode_t monster_hwmon_is_visible(const void *drvdata,
                                        enum hwmon_sensor_types type,
                                        u32 attr,
                                        int channel)
{
    switch (type) {
    case hwmon_temp:
        if (channel <= 1 &&
            (attr == hwmon_temp_input ||
             attr == hwmon_temp_label))
            return 0444;
        break;

    case hwmon_fan:
        if (channel <= 1 &&
            (attr == hwmon_fan_input ||
             attr == hwmon_fan_label))
            return 0444;
        break;

    default:
        break;
    }

    return 0;
}

static int monster_sensor_fetch(struct monster_abra_data *data,
                                enum monster_sensor sensor,
                                long *val)
{
    u8 raw;
    int ret;

    switch (sensor) {
    case MONSTER_SENSOR_CPU_TEMP:
    case MONSTER_SENSOR_GPU_TEMP:
        ret = monster_ec_read(
            data,
            sensor == MONSTER_SENSOR_CPU_TEMP ? EC_CPU_TEMP : EC_GPU_TEMP,
            &raw
        );
        if (ret)
            return ret;

        *val = (long)raw * 1000;
        return 0;

    case MONSTER_SENSOR_FAN1:
        return monster_read_fan(data, EC_FAN1_RPM_HI, EC_FAN1_RPM_LO, val);

    case MONSTER_SENSOR_FAN2:
        return monster_read_fan(data, EC_FAN2_RPM_HI, EC_FAN2_RPM_LO, val);

    default:
        return -EOPNOTSUPP;
    }
}

static int monster_sensor_read(struct monster_abra_data *data,
                               enum monster_sensor sensor,
                               long *val)
{
    struct monster_sensor_cache *cache = &data->sensor_cache[sensor];
    unsigned long max_age = msecs_to_jiffies(READ_ONCE(sensor_cache_ms));
    long fresh;
    int ret = 0;

    mutex_lock(&data->cache_lock);

    if (!max_age || !cache->valid ||
        time_after(jiffies, cache->updated + max_age)) {
        ret = monster_sensor_fetch(data, sensor, &fresh);
        if (ret)
            goto out;

        cache->value = fresh;
        cache->updated = jiffies;
        cache->valid = true;
    }

    *val = cache->value;

out:
    mutex_unlock(&data->cache_lock);
    return ret;
}

static int monster_hwmon_read(struct device *dev,
                              enum hwmon_sensor_types type,
                              u32 attr,
                              int channel,
                              long *val)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);

    switch (type) {
    case hwmon_temp:
        if (attr != hwmon_temp_input || channel > 1)
            return -EOPNOTSUPP;

        return monster_sensor_read(
            data,
            channel == 0 ? MONSTER_SENSOR_CPU_TEMP : MONSTER_SENSOR_GPU_TEMP,
            val
        );

    case hwmon_fan:
        if (attr != hwmon_fan_input || channel > 1)
            return -EOPNOTSUPP;

        return monster_sensor_read(
            data,
            channel == 0 ? MONSTER_SENSOR_FAN1 : MONSTER_SENSOR_FAN2,
            val
        );

    default:
        return -EOPNOTSUPP;
    }
}

static int monster_hwmon_read_string(struct device *dev,
                                     enum hwmon_sensor_types type,
                                     u32 attr,
                                     int channel,
                                     const char **str)
{
    switch (type) {
    case hwmon_temp:
        if (attr != hwmon_temp_label)
            return -EOPNOTSUPP;

        if (channel == 0)
            *str = "CPU";
        else if (channel == 1)
            *str = "GPU";
        else
            return -EOPNOTSUPP;

        return 0;

    case hwmon_fan:
        if (attr != hwmon_fan_label)
            return -EOPNOTSUPP;

        if (channel == 0)
            *str = "Main Fan";
        else if (channel == 1)
            *str = "Secondary Fan";
        else
            return -EOPNOTSUPP;

        return 0;

    default:
        return -EOPNOTSUPP;
    }
}

static const struct hwmon_ops monster_hwmon_ops = {
    .is_visible  = monster_hwmon_is_visible,
    .read        = monster_hwmon_read,
    .read_string = monster_hwmon_read_string,
};

static const struct hwmon_channel_info * const monster_hwmon_info[] = {
    HWMON_CHANNEL_INFO(
        temp,
        HWMON_T_INPUT | HWMON_T_LABEL,
        HWMON_T_INPUT | HWMON_T_LABEL
    ),
    HWMON_CHANNEL_INFO(
        fan,
        HWMON_F_INPUT | HWMON_F_LABEL,
        HWMON_F_INPUT | HWMON_F_LABEL
    ),
    NULL
};

static const struct hwmon_chip_info monster_chip_info = {
    .ops = &monster_hwmon_ops,
    .info = monster_hwmon_info,
};

/* -------------------------------------------------------------------------- */
/* RGB KEYBOARD                                                               */
/* -------------------------------------------------------------------------- */

static int __monster_apply_base_color(struct monster_abra_data *data,
                                      u8 r, u8 g, u8 b)
{
    u8 trigger;
    int ret;

    ret = __monster_ec_write(data, EC_RGB_RED, r);
    if (ret)
        return ret;

    ret = __monster_ec_write(data, EC_RGB_GREEN, g);
    if (ret)
        return ret;

    ret = __monster_ec_write(data, EC_RGB_BLUE, b);
    if (ret)
        return ret;

    ret = __monster_ec_read(data, EC_RGB_TRIGGER, &trigger);
    if (ret)
        return ret;

    return __monster_ec_write(
        data,
        EC_RGB_TRIGGER,
        trigger | RGB_APPLY_BIT
    );
}

static int __monster_set_rainbow_locked(struct monster_abra_data *data,
                                         bool enable)
{
    u8 trigger;
    int ret;

    ret = __monster_ec_read(data, EC_RGB_TRIGGER, &trigger);
    if (ret)
        return ret;

    if (enable)
        trigger |= RGB_RAINBOW_BIT;
    else
        trigger &= ~RGB_RAINBOW_BIT;

    return __monster_ec_write(data, EC_RGB_TRIGGER, trigger);
}

static int monster_keyboard_effect_set(struct monster_abra_data *data,
                                       const char *effect)
{
    int breathing = 0;
    int ret;

    if (sysfs_streq(effect, "breathing1"))
        breathing = 1;
    else if (sysfs_streq(effect, "breathing2"))
        breathing = 2;
    else if (sysfs_streq(effect, "breathing3"))
        breathing = 3;
    else if (sysfs_streq(effect, "breathing4"))
        breathing = 4;
    else if (!sysfs_streq(effect, "static") &&
             !sysfs_streq(effect, "rainbow"))
        return -EINVAL;

    mutex_lock(&data->control_lock);
    mutex_lock(&data->lock);

    /*
     * These are the only effect controls exposed here:
     *
     *   0x0767 bit 7  - OEM Start/StopRainbowMode()
     *   0x07C5 1..4   - OEM StartBreathingMode(index)
     *   0x07C5 0      - OEM StopBreathingMode()
     *
     * Do not add unverified effect registers to this interface.
     */
    if (sysfs_streq(effect, "static")) {
        ret = __monster_ec_write(data, EC_RGB_BREATH, 0);
        if (!ret)
            ret = __monster_set_rainbow_locked(data, false);

    } else if (sysfs_streq(effect, "rainbow")) {
        /* OEM stops other animation, clears stored RGB, then sets bit 7. */
        ret = __monster_ec_write(data, EC_RGB_BREATH, 0);
        if (ret)
            goto out;

        ret = __monster_ec_write(data, EC_RGB_RED, 0);
        if (ret)
            goto out;

        ret = __monster_ec_write(data, EC_RGB_GREEN, 0);
        if (ret)
            goto out;

        ret = __monster_ec_write(data, EC_RGB_BLUE, 0);
        if (ret)
            goto out;

        /*
         * Keep the driver's stored/base cache coherent with the EC.
         * The LED multicolor intensity remains unchanged so userspace can
         * restore the remembered static color after leaving rainbow mode.
         */
        data->base_r = 0;
        data->base_g = 0;
        data->base_b = 0;
        data->base_dirty = false;

        ret = __monster_set_rainbow_locked(data, true);

    } else {
        /* Breathing 1..4. Clear rainbow first, then select OEM index. */
        ret = __monster_set_rainbow_locked(data, false);
        if (!ret)
            ret = __monster_ec_write(data, EC_RGB_BREATH, breathing);
    }

out:
    mutex_unlock(&data->lock);
    mutex_unlock(&data->control_lock);
    return ret;
}

static int monster_keyboard_effect_get(struct monster_abra_data *data,
                                       u8 *trigger, u8 *breathing)
{
    int ret;

    mutex_lock(&data->control_lock);
    mutex_lock(&data->lock);

    ret = __monster_ec_read(data, EC_RGB_TRIGGER, trigger);
    if (!ret)
        ret = __monster_ec_read(data, EC_RGB_BREATH, breathing);

    mutex_unlock(&data->lock);
    mutex_unlock(&data->control_lock);

    return ret;
}

static int monster_led_set(struct led_classdev *cdev,
                           enum led_brightness brightness)
{
    struct led_classdev_mc *mc = lcdev_to_mccdev(cdev);
    struct monster_abra_data *data =
        container_of(mc, struct monster_abra_data, mc_cdev);

    unsigned int max = cdev->max_brightness;

    u8 base_r, base_g, base_b;
    u8 out_r, out_g, out_b;

    bool base_changed;
    int ret = 0;

    /*
     * Linux LED core:
     *
     * output = brightness * intensity / max_brightness
     */
    led_mc_calc_color_components(mc, brightness);

    base_r = DIV_ROUND_CLOSEST(
        mc->subled_info[0].intensity * RGB_BASE_MAX,
        max
    );

    base_g = DIV_ROUND_CLOSEST(
        mc->subled_info[1].intensity * RGB_BASE_MAX,
        max
    );

    base_b = DIV_ROUND_CLOSEST(
        mc->subled_info[2].intensity * RGB_BASE_MAX,
        max
    );

    out_r = mc->subled_info[0].brightness;
    out_g = mc->subled_info[1].brightness;
    out_b = mc->subled_info[2].brightness;

    mutex_lock(&data->lock);

    base_changed =
        base_r != data->base_r ||
        base_g != data->base_g ||
        base_b != data->base_b;

    /*
     * Keep firmware's stored/base RGB state in sync with Linux.
     *
     * If brightness is zero, don't trigger it yet because doing so
     * can briefly illuminate the keyboard before we write 0 output.
     */
    if (base_changed) {
        ret = __monster_ec_write(data, EC_RGB_RED, base_r);
        if (ret)
            goto out;

        ret = __monster_ec_write(data, EC_RGB_GREEN, base_g);
        if (ret)
            goto out;

        ret = __monster_ec_write(data, EC_RGB_BLUE, base_b);
        if (ret)
            goto out;

        data->base_r = base_r;
        data->base_g = base_g;
        data->base_b = base_b;

        if (brightness == 0) {
            data->base_dirty = true;
        } else {
            ret = __monster_apply_base_color(
                data,
                base_r,
                base_g,
                base_b
            );

            if (ret)
                goto out;

            data->base_dirty = false;
        }
    } else if (brightness != 0 && data->base_dirty) {
        ret = __monster_apply_base_color(
            data,
            data->base_r,
            data->base_g,
            data->base_b
        );

        if (ret)
            goto out;

        data->base_dirty = false;
    }

    /*
     * Effective output.
     * These are the 0..200 values we verified experimentally.
     */
    ret = __monster_ec_write(data, EC_KBD_RED, out_r);
    if (ret)
        goto out;

    ret = __monster_ec_write(data, EC_KBD_GREEN, out_g);
    if (ret)
        goto out;

    ret = __monster_ec_write(data, EC_KBD_BLUE, out_b);

out:
    mutex_unlock(&data->lock);
    return ret;
}

static unsigned int monster_initial_brightness(
    struct monster_abra_data *data,
    u8 out_r, u8 out_g, u8 out_b,
    unsigned int max)
{
    unsigned int brightness = 0;
    unsigned int candidate;
    unsigned int intensity;
    u8 output;

    int i;

    for (i = 0; i < 3; i++) {
        intensity = data->subleds[i].intensity;

        if (!intensity)
            continue;

        if (i == 0)
            output = out_r;
        else if (i == 1)
            output = out_g;
        else
            output = out_b;

        candidate = DIV_ROUND_CLOSEST(
            (unsigned int)output * max,
            intensity
        );

        if (candidate > brightness)
            brightness = candidate;
    }

    if (brightness > max)
        brightness = max;

    return brightness;
}

static int monster_register_keyboard_led(struct monster_abra_data *data)
{
    struct led_classdev *cdev = &data->mc_cdev.led_cdev;

    u8 support;
    u8 max_brightness;

    u8 base_r, base_g, base_b;
    u8 out_r, out_g, out_b;

    unsigned int brightness;
    int ret;

    ret = monster_ec_read(data, EC_SUPPORT_2, &support);
    if (ret)
        return ret;

    if (!(support & RGB_SUPPORT_BIT))
        return -ENODEV;

    ret = monster_ec_read(data, EC_KBD_MAX, &max_brightness);
    if (ret)
        return ret;

    if (!max_brightness)
        return -EINVAL;

    ret = monster_ec_read(data, EC_RGB_RED, &base_r);
    if (ret)
        return ret;

    ret = monster_ec_read(data, EC_RGB_GREEN, &base_g);
    if (ret)
        return ret;

    ret = monster_ec_read(data, EC_RGB_BLUE, &base_b);
    if (ret)
        return ret;

    ret = monster_ec_read(data, EC_KBD_RED, &out_r);
    if (ret)
        return ret;

    ret = monster_ec_read(data, EC_KBD_GREEN, &out_g);
    if (ret)
        return ret;

    ret = monster_ec_read(data, EC_KBD_BLUE, &out_b);
    if (ret)
        return ret;

    data->base_r = base_r;
    data->base_g = base_g;
    data->base_b = base_b;
    data->base_dirty = false;

    data->subleds[0].color_index = LED_COLOR_ID_RED;
    data->subleds[1].color_index = LED_COLOR_ID_GREEN;
    data->subleds[2].color_index = LED_COLOR_ID_BLUE;

    data->subleds[0].max_intensity = max_brightness;
    data->subleds[1].max_intensity = max_brightness;
    data->subleds[2].max_intensity = max_brightness;

    /*
     * Stored RGB is 0..50.
     * Linux multicolor intensity uses 0..max_brightness (200 here).
     */
    data->subleds[0].intensity =
        DIV_ROUND_CLOSEST(
            (unsigned int)base_r * max_brightness,
            RGB_BASE_MAX
        );

    data->subleds[1].intensity =
        DIV_ROUND_CLOSEST(
            (unsigned int)base_g * max_brightness,
            RGB_BASE_MAX
        );

    data->subleds[2].intensity =
        DIV_ROUND_CLOSEST(
            (unsigned int)base_b * max_brightness,
            RGB_BASE_MAX
        );

    data->mc_cdev.num_colors = 3;
    data->mc_cdev.subled_info = data->subleds;

    cdev->name = "monster:rgb:kbd_backlight";
    cdev->max_brightness = max_brightness;
    cdev->color = LED_COLOR_ID_RGB;
    cdev->brightness_set_blocking = monster_led_set;
    /* Fn backlight keys change the level in the EC; tell userspace (OSD). */
    cdev->flags |= LED_BRIGHT_HW_CHANGED;
    /*
     * Don't let the LED core write LED_OFF when the driver unloads: after
     * that the EC kept the keyboard dark even once new values were written,
     * so every driver update left the backlight off.
     */
    cdev->flags |= LED_RETAIN_AT_SHUTDOWN;

    brightness = monster_initial_brightness(
        data,
        out_r,
        out_g,
        out_b,
        max_brightness
    );

    /*
     * The effective output registers read back as 0 after power-on even
     * though the keyboard is lit: the EC starts at full brightness with its
     * default turquoise (stored RGB 0,50,50). Trust the stored colour then,
     * instead of reporting the keyboard as off.
     */
    if (!brightness && !out_r && !out_g && !out_b &&
        (base_r || base_g || base_b))
        brightness = max_brightness;

    cdev->brightness = brightness;

    ret = devm_led_classdev_multicolor_register(
        &data->wdev->dev,
        &data->mc_cdev
    );

    if (ret)
        return ret;

    dev_info(
        &data->wdev->dev,
        "RGB keyboard registered: max=%u brightness=%u RGB=%u,%u,%u\n",
        max_brightness,
        brightness,
        data->subleds[0].intensity,
        data->subleds[1].intensity,
        data->subleds[2].intensity
    );

    return 0;
}


/*
 * The hotkey events arrive on a separate WMI device, so the events driver
 * reaches the main instance through this pointer. Cleared in remove()
 * before the devm-managed LED goes away.
 */
static DEFINE_MUTEX(monster_active_lock);
static struct monster_abra_data *monster_active;

static void monster_remove(struct wmi_device *wdev)
{
    struct monster_abra_data *data = dev_get_drvdata(&wdev->dev);
    u8 mode;
    int ret;

    if (!data)
        return;

    mutex_lock(&monster_active_lock);
    monster_active = NULL;
    mutex_unlock(&monster_active_lock);

    /*
     * Safety:
     * Never leave the EC in manual/max fan mode when the driver unloads.
     * Clear the verified 0x40 manual/full-fan control bit and return fan
     * ownership to the firmware.
     */
    ret = monster_ec_read(data, 0x0751, &mode);

    if (!ret) {
        mutex_lock(&data->lock);
        ret = __monster_ec_write(data, 0x0751, mode & ~0x40);
        mutex_unlock(&data->lock);
    }

    if (ret)
        dev_warn(&wdev->dev,
                 "Failed to restore EC automatic fan control: %d\n",
                 ret);
    else
        dev_info(&wdev->dev,
                 "EC fan control restored to automatic mode\n");
}


/* -------------------------------------------------------------------------- */
/* PRODUCTION CONTROL API                                                     */
/* -------------------------------------------------------------------------- */

#define MONSTER_FAN_AUTO    0
#define MONSTER_FAN_MANUAL  1
#define MONSTER_FAN_MAX     2

/*
 * 0xff was experimentally confirmed to stop both fans on this firmware.
 *
 * 0xc8 (200) reaches approximately the physical maximum of the currently
 * installed fans and is the known safe upper bound.
 *
 * Until the low end is characterized properly, keep a conservative raw
 * lower bound of 80 for manual mode.
 */
#define MONSTER_FAN_MANUAL_MIN  80
#define MONSTER_FAN_MANUAL_MAX  200


static int monster_fan_auto(struct monster_abra_data *data)
{
    u8 mode;
    int ret;

    mutex_lock(&data->control_lock);

    /*
     * monster_ec_read() handles data->lock internally.
     * Never hold data->lock while calling it.
     */
    ret = monster_ec_read(data, 0x0751, &mode);

    if (!ret) {
        mutex_lock(&data->lock);
        ret = __monster_ec_write(data, 0x0751, mode & ~0x40);
        mutex_unlock(&data->lock);
    }

    if (!ret)
        data->fan_control_mode = MONSTER_FAN_AUTO;

    mutex_unlock(&data->control_lock);

    return ret;
}


static int monster_fan_manual_apply(struct monster_abra_data *data)
{
    u8 mode;
    int ret;
    int i;

    mutex_lock(&data->control_lock);

    ret = monster_ec_read(data, 0x0751, &mode);

    if (!ret) {
        mutex_lock(&data->lock);

        ret = __monster_ec_write(data, 0x0751, mode | 0x40);

        if (!ret) {
            for (i = 0; i < 10; i++) {
                ret = __monster_ec_write(data, 0x1804,
                                         data->fan1_manual);
                if (ret)
                    break;

                ret = __monster_ec_write(data, 0x1809,
                                         data->fan2_manual);
                if (ret)
                    break;

                usleep_range(8000, 12000);
            }
        }

        mutex_unlock(&data->lock);
    }

    if (!ret)
        data->fan_control_mode = MONSTER_FAN_MANUAL;

    mutex_unlock(&data->control_lock);

    return ret;
}


static int monster_fan_max(struct monster_abra_data *data)
{
    u8 mode;
    int ret;

    mutex_lock(&data->control_lock);

    ret = monster_ec_read(data, 0x0751, &mode);

    /*
     * If manual/full-fan mode was already active, clear the control
     * bit briefly so the EC can take ownership again before requesting
     * firmware Max Fan.
     */
    if (!ret && (mode & 0x40)) {
        mutex_lock(&data->lock);
        ret = __monster_ec_write(data, 0x0751, mode & ~0x40);
        mutex_unlock(&data->lock);

        if (!ret)
            msleep(100);
    }

    if (!ret) {
        ret = monster_ec_read(data, 0x0751, &mode);

        if (!ret) {
            mutex_lock(&data->lock);
            ret = __monster_ec_write(data, 0x0751, mode | 0x40);
            mutex_unlock(&data->lock);
        }
    }

    if (!ret)
        data->fan_control_mode = MONSTER_FAN_MAX;

    mutex_unlock(&data->control_lock);

    return ret;
}


#define MONSTER_MODE_CACHE_MS    3000   /* a bit more than the 2 s poll */

static void monster_mode_cache_store(struct monster_abra_data *data, u8 bits)
{
    spin_lock(&data->mode_lock);
    data->mode_bits = bits;
    data->mode_seen = jiffies;
    data->mode_valid = true;
    spin_unlock(&data->mode_lock);
}

static bool monster_mode_cache_get(struct monster_abra_data *data, u8 *bits)
{
    bool fresh;

    spin_lock(&data->mode_lock);
    fresh = data->mode_valid &&
            !time_after(jiffies, data->mode_seen +
                                 msecs_to_jiffies(MONSTER_MODE_CACHE_MS));
    if (fresh)
        *bits = data->mode_bits;
    spin_unlock(&data->mode_lock);

    return fresh;
}

static int monster_profile_set(struct monster_abra_data *data,
                               const char *profile)
{
    u8 mode;
    u8 bits;
    int ret;

    if (sysfs_streq(profile, "power_save"))
        bits = 0xA0;
    else if (sysfs_streq(profile, "enthusiast"))
        bits = 0x00;
    else if (sysfs_streq(profile, "overboost"))
        bits = 0x10;
    else if (sysfs_streq(profile, "gaming"))
        bits = 0x20;    /* "Oyun modu": the fan button toggles 0xA0 <-> 0x20 */
    else
        return -EINVAL;

    mutex_lock(&data->control_lock);

    ret = monster_ec_read(data, 0x0751, &mode);

    if (!ret) {
        /*
         * Preserve 0x40 fan-control bit and unrelated bits.
         */
        mode &= ~0xB0;
        mode |= bits;

        mutex_lock(&data->lock);
        ret = __monster_ec_write(data, 0x0751, mode);
        mutex_unlock(&data->lock);

        if (!ret)
            monster_mode_cache_store(data, bits);
    }

    mutex_unlock(&data->control_lock);

    return ret;
}


/* fan_mode --------------------------------------------------------- */

static ssize_t fan_mode_show(struct device *dev,
                             struct device_attribute *attr,
                             char *buf)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);

    if (!data)
        return -ENODEV;

    switch (data->fan_control_mode) {
    case MONSTER_FAN_MANUAL:
        return sysfs_emit(buf, "manual\n");

    case MONSTER_FAN_MAX:
        return sysfs_emit(buf, "max\n");

    case MONSTER_FAN_AUTO:
    default:
        return sysfs_emit(buf, "auto\n");
    }
}


static ssize_t fan_mode_store(struct device *dev,
                              struct device_attribute *attr,
                              const char *buf,
                              size_t count)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    int ret;

    if (!data)
        return -ENODEV;

    if (sysfs_streq(buf, "auto"))
        ret = monster_fan_auto(data);
    else if (sysfs_streq(buf, "manual"))
        ret = monster_fan_manual_apply(data);
    else if (sysfs_streq(buf, "max"))
        ret = monster_fan_max(data);
    else
        return -EINVAL;

    if (ret)
        return ret;

    return count;
}

static DEVICE_ATTR_RW(fan_mode);


/* fan1_level ------------------------------------------------------- */

static ssize_t fan1_level_show(struct device *dev,
                               struct device_attribute *attr,
                               char *buf)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);

    if (!data)
        return -ENODEV;

    return sysfs_emit(buf, "%u\n", data->fan1_manual);
}


static ssize_t fan1_level_store(struct device *dev,
                                struct device_attribute *attr,
                                const char *buf,
                                size_t count)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    unsigned int value;
    int ret;

    if (!data)
        return -ENODEV;

    ret = kstrtouint(buf, 0, &value);
    if (ret)
        return ret;

    if (value < MONSTER_FAN_MANUAL_MIN ||
        value > MONSTER_FAN_MANUAL_MAX)
        return -ERANGE;

    data->fan1_manual = value;

    if (data->fan_control_mode == MONSTER_FAN_MANUAL) {
        ret = monster_fan_manual_apply(data);
        if (ret)
            return ret;
    }

    return count;
}

static DEVICE_ATTR_RW(fan1_level);


/* fan2_level ------------------------------------------------------- */

static ssize_t fan2_level_show(struct device *dev,
                               struct device_attribute *attr,
                               char *buf)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);

    if (!data)
        return -ENODEV;

    return sysfs_emit(buf, "%u\n", data->fan2_manual);
}


static ssize_t fan2_level_store(struct device *dev,
                                struct device_attribute *attr,
                                const char *buf,
                                size_t count)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    unsigned int value;
    int ret;

    if (!data)
        return -ENODEV;

    ret = kstrtouint(buf, 0, &value);
    if (ret)
        return ret;

    if (value < MONSTER_FAN_MANUAL_MIN ||
        value > MONSTER_FAN_MANUAL_MAX)
        return -ERANGE;

    data->fan2_manual = value;

    if (data->fan_control_mode == MONSTER_FAN_MANUAL) {
        ret = monster_fan_manual_apply(data);
        if (ret)
            return ret;
    }

    return count;
}

static DEVICE_ATTR_RW(fan2_level);


/* odm_profile ------------------------------------------------------ */

static ssize_t odm_profile_show(struct device *dev,
                                struct device_attribute *attr,
                                char *buf)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    u8 mode;
    u8 bits;
    int ret;

    if (!data)
        return -ENODEV;

    /*
     * Fresh value from the 2 s profile poll (or a recent write): no EC
     * access. Otherwise read the EC.
     *
     * control_lock serializes high-level operations.
     * monster_ec_read() manages the low-level EC mutex itself.
     */
    if (!monster_mode_cache_get(data, &bits)) {
        mutex_lock(&data->control_lock);
        ret = monster_ec_read(data, 0x0751, &mode);
        mutex_unlock(&data->control_lock);

        if (ret)
            return ret;

        bits = mode & 0xB0;
        monster_mode_cache_store(data, bits);
    }

    switch (bits) {
    case 0xA0:
        return sysfs_emit(buf, "power_save\n");

    case 0x00:
        return sysfs_emit(buf, "enthusiast\n");

    case 0x10:
        return sysfs_emit(buf, "overboost\n");
    case 0x20:
        return sysfs_emit(buf, "gaming\n");

    default:
        return sysfs_emit(buf, "unknown:0x%02x\n", bits);
    }
}


static ssize_t odm_profile_store(struct device *dev,
                                 struct device_attribute *attr,
                                 const char *buf,
                                 size_t count)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    int ret;

    if (!data)
        return -ENODEV;

    ret = monster_profile_set(data, buf);
    if (ret)
        return ret;

    return count;
}

static DEVICE_ATTR_RW(odm_profile);



/* kbd_effect ------------------------------------------------------- */

static ssize_t kbd_effect_show(struct device *dev,
                               struct device_attribute *attr,
                               char *buf)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    u8 trigger;
    u8 breathing;
    int ret;

    if (!data)
        return -ENODEV;

    ret = monster_keyboard_effect_get(data, &trigger, &breathing);
    if (ret)
        return ret;

    if (trigger & RGB_RAINBOW_BIT)
        return sysfs_emit(buf, "rainbow\n");

    if (breathing >= 1 && breathing <= 4)
        return sysfs_emit(buf, "breathing%u\n", breathing);

    return sysfs_emit(buf, "static\n");
}

static ssize_t kbd_effect_store(struct device *dev,
                                struct device_attribute *attr,
                                const char *buf,
                                size_t count)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    int ret;

    if (!data)
        return -ENODEV;

    ret = monster_keyboard_effect_set(data, buf);
    if (ret)
        return ret;

    return count;
}

static DEVICE_ATTR_RW(kbd_effect);

/* super_key_lock --------------------------------------------------- */

/*
 * Windows (super) key lock, as in the mainline uniwill-laptop driver:
 *   0x0765 bit 5  SUPPORT_1: feature present
 *   0x0768 bit 0  SWITCH_STATUS: 1 = locked
 *   0x0767 bit 0  TRIGGER: writing 1 toggles the lock (the EC can only toggle)
 */
#define EC_SUPPORT_1            0x0765
#define SUPER_KEY_SUPPORT_BIT   BIT(5)
#define EC_SWITCH_STATUS        0x0768
#define SUPER_KEY_LOCKED_BIT    BIT(0)
#define TRIGGER_SUPER_KEY_BIT   BIT(0)

static ssize_t super_key_lock_show(struct device *dev,
                                   struct device_attribute *attr,
                                   char *buf)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    u8 status;
    int ret;

    if (!data)
        return -ENODEV;

    ret = monster_ec_read(data, EC_SWITCH_STATUS, &status);
    if (ret)
        return ret;

    return sysfs_emit(buf, "%d\n", !!(status & SUPER_KEY_LOCKED_BIT));
}

static ssize_t super_key_lock_store(struct device *dev,
                                    struct device_attribute *attr,
                                    const char *buf,
                                    size_t count)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    u8 status, trigger;
    bool lock;
    int ret;

    if (!data)
        return -ENODEV;

    ret = kstrtobool(buf, &lock);
    if (ret)
        return ret;

    mutex_lock(&data->control_lock);
    mutex_lock(&data->lock);

    ret = __monster_ec_read(data, EC_SWITCH_STATUS, &status);
    if (ret || lock == !!(status & SUPER_KEY_LOCKED_BIT))
        goto out;   /* error, or already in the requested state */

    ret = __monster_ec_read(data, EC_RGB_TRIGGER, &trigger);
    if (!ret)
        ret = __monster_ec_write(data, EC_RGB_TRIGGER,
                                 trigger | TRIGGER_SUPER_KEY_BIT);

out:
    mutex_unlock(&data->lock);
    mutex_unlock(&data->control_lock);

    /* Let poll()ing userspace (the OSD) know; the EC may not send an event */
    if (!ret)
        sysfs_notify(&dev->kobj, "control", "super_key_lock");

    return ret ? ret : count;
}

static DEVICE_ATTR_RW(super_key_lock);


/* control group ---------------------------------------------------- */

static struct attribute *monster_control_attrs[] = {
    &dev_attr_fan_mode.attr,
    &dev_attr_fan1_level.attr,
    &dev_attr_fan2_level.attr,
    &dev_attr_odm_profile.attr,
    &dev_attr_kbd_effect.attr,
    &dev_attr_super_key_lock.attr,
    NULL,
};

static umode_t monster_control_is_visible(struct kobject *kobj,
                                          struct attribute *attr, int n)
{
    struct monster_abra_data *data = dev_get_drvdata(kobj_to_dev(kobj));
    u8 support;

    if (attr == &dev_attr_super_key_lock.attr &&
        (!data || monster_ec_read(data, EC_SUPPORT_1, &support) ||
         !(support & SUPER_KEY_SUPPORT_BIT)))
        return 0;

    return attr->mode;
}

static const struct attribute_group monster_control_group = {
    .name = "control",
    .attrs = monster_control_attrs,
    .is_visible = monster_control_is_visible,
};


static int monster_controls_init(struct monster_abra_data *data)
{
    u8 value;

    mutex_init(&data->control_lock);

    data->fan_control_mode = MONSTER_FAN_AUTO;

    /*
     * Seed the manual values from the EC if they are already inside our
     * validated range. Otherwise use a conservative default.
     */
    data->fan1_manual = 100;
    data->fan2_manual = 100;

    if (!monster_ec_read(data, 0x1804, &value) &&
        value >= MONSTER_FAN_MANUAL_MIN &&
        value <= MONSTER_FAN_MANUAL_MAX)
        data->fan1_manual = value;

    if (!monster_ec_read(data, 0x1809, &value) &&
        value >= MONSTER_FAN_MANUAL_MIN &&
        value <= MONSTER_FAN_MANUAL_MAX)
        data->fan2_manual = value;

    return devm_device_add_group(&data->wdev->dev,
                                 &monster_control_group);
}


/* -------------------------------------------------------------------------- */
/* PLATFORM PROFILE                                                           */
/* -------------------------------------------------------------------------- */

#define MONSTER_PROFILE_MASK     0xB0
#define MONSTER_PROFILE_OFFICE   0xA0   /* "Ofis modu"  -> low-power   */
#define MONSTER_PROFILE_GAMING   0x20   /* "Oyun modu"  -> performance */
#define MONSTER_PROFILE_POLL_MS  2000

static int monster_profile_bits(struct monster_abra_data *data, u8 *bits)
{
    u8 mode;
    int ret;

    ret = monster_ec_read(data, 0x0751, &mode);
    if (ret)
        return ret;

    *bits = mode & MONSTER_PROFILE_MASK;
    monster_mode_cache_store(data, *bits);
    return 0;
}

static int monster_pp_probe(void *drvdata, unsigned long *choices)
{
    set_bit(PLATFORM_PROFILE_LOW_POWER, choices);
    set_bit(PLATFORM_PROFILE_PERFORMANCE, choices);
    return 0;
}

static int monster_pp_get(struct device *dev,
                          enum platform_profile_option *profile)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    u8 bits;
    int ret;

    ret = monster_profile_bits(data, &bits);
    if (ret)
        return ret;

    /*
     * Only office/gaming are reachable with the fan button; the legacy
     * enthusiast/overboost values set via odm_profile count as performance.
     */
    *profile = bits == MONSTER_PROFILE_OFFICE ? PLATFORM_PROFILE_LOW_POWER
                                              : PLATFORM_PROFILE_PERFORMANCE;
    return 0;
}

static int monster_pp_set(struct device *dev,
                          enum platform_profile_option profile)
{
    struct monster_abra_data *data = dev_get_drvdata(dev);
    int ret;

    switch (profile) {
    case PLATFORM_PROFILE_LOW_POWER:
        ret = monster_profile_set(data, "power_save");
        break;
    case PLATFORM_PROFILE_PERFORMANCE:
        ret = monster_profile_set(data, "gaming");
        break;
    default:
        return -EOPNOTSUPP;
    }

    /* Our own change: don't report it back as a button press. */
    if (!ret)
        monster_profile_bits(data, &data->profile_bits);

    return ret;
}

static const struct platform_profile_ops monster_pp_ops = {
    .probe = monster_pp_probe,
    .profile_get = monster_pp_get,
    .profile_set = monster_pp_set,
};

/*
 * Kernel-side safety net for manual fan control: if userspace set slow fans
 * and then hung or crashed, give the fans back to the EC before the CPU gets
 * hot. Runs from the 2 s profile poll, so it needs no extra EC traffic beyond
 * one (cached) temperature read.
 */
#define MONSTER_FAN_FAILSAFE_MC  88000

static void monster_fan_failsafe(struct monster_abra_data *data)
{
    long temp;

    if (READ_ONCE(data->fan_control_mode) != MONSTER_FAN_MANUAL)
        return;

    if (monster_sensor_read(data, MONSTER_SENSOR_CPU_TEMP, &temp))
        return;

    if (temp >= MONSTER_FAN_FAILSAFE_MC && !monster_fan_auto(data))
        dev_warn(&data->wdev->dev,
                 "CPU at %ld C in manual fan mode, fans returned to EC control\n",
                 temp / 1000);
}

static void monster_profile_work(struct work_struct *work)
{
    struct monster_abra_data *data =
        container_of(to_delayed_work(work), struct monster_abra_data,
                     profile_work);
    u8 bits;

    if (!monster_profile_bits(data, &bits) && bits != data->profile_bits) {
        data->profile_bits = bits;
        platform_profile_notify(data->ppdev);
    }

    monster_fan_failsafe(data);

    schedule_delayed_work(&data->profile_work,
                          msecs_to_jiffies(MONSTER_PROFILE_POLL_MS));
}

static int monster_platform_profile_init(struct monster_abra_data *data)
{
    struct device *dev = &data->wdev->dev;
    int ret;

    ret = monster_profile_bits(data, &data->profile_bits);
    if (ret)
        return ret;

    data->ppdev = devm_platform_profile_register(dev, DRIVER_NAME, data,
                                                 &monster_pp_ops);
    if (IS_ERR(data->ppdev))
        return PTR_ERR(data->ppdev);

    /* Registered after the profile device, so it is cancelled before it. */
    ret = devm_delayed_work_autocancel(dev, &data->profile_work,
                                       monster_profile_work);
    if (ret)
        return ret;

    schedule_delayed_work(&data->profile_work,
                          msecs_to_jiffies(MONSTER_PROFILE_POLL_MS));
    return 0;
}

/* -------------------------------------------------------------------------- */
/* DEBUGFS                                                                    */
/* -------------------------------------------------------------------------- */

/*
 * /sys/kernel/debug/monster_abra/ec_regs
 *
 * Dumps a fixed list of Uniwill EC registers (names from the mainline
 * uniwill-laptop driver). Read-only on purpose: nothing here writes to the
 * EC, and read-only debugfs files keep working under Secure Boot lockdown.
 */
static const struct {
    u16 addr;
    const char *name;
} monster_dbg_regs[] = {
    { 0x0740, "PROJECT_ID" },
    { 0x0741, "AP_OEM" },
    { 0x0742, "SUPPORT_5" },
    { 0x074E, "BIOS_OEM" },
    { 0x0751, "MANUAL_FAN_CTRL (mode)" },
    { 0x0765, "SUPPORT_1" },
    { 0x0766, "SUPPORT_2" },
    { 0x0767, "TRIGGER" },
    { 0x0768, "SWITCH_STATUS" },
    { 0x0782, "BIOS_OEM_2" },
    { 0x0783, "PL1_SETTING" },
    { 0x0784, "PL2_SETTING" },
    { 0x0785, "PL4_SETTING" },
    { 0x078C, "KBD_STATUS" },
    { 0x078E, "FAN_CTRL (bit3 = charging profile)" },
    { 0x07A3, "BIOS_OEM_3" },
    { 0x07A4, "BIOS_BYTE" },
    { 0x07A5, "OEM_3" },
    { 0x07A6, "OEM_4 (bits5:4 = charging profile)" },
    { 0x07B9, "CHARGE_CTRL (bits6:0 = limit %)" },
};

static int monster_ec_regs_show(struct seq_file *s, void *unused)
{
    struct monster_abra_data *data = s->private;
    char bits[9];
    u8 value;
    int i, bit;

    for (i = 0; i < ARRAY_SIZE(monster_dbg_regs); i++) {
        if (monster_ec_read(data, monster_dbg_regs[i].addr, &value)) {
            seq_printf(s, "0x%04x  --    --------  %s (read failed)\n",
                       monster_dbg_regs[i].addr, monster_dbg_regs[i].name);
            continue;
        }

        /* the kernel's printf has no %b */
        for (bit = 0; bit < 8; bit++)
            bits[bit] = value & BIT(7 - bit) ? '1' : '0';
        bits[8] = '\0';

        seq_printf(s, "0x%04x  0x%02x  %s  %s\n",
                   monster_dbg_regs[i].addr, value, bits,
                   monster_dbg_regs[i].name);
    }

    return 0;
}
DEFINE_SHOW_ATTRIBUTE(monster_ec_regs);

static void monster_debugfs_remove(void *dir)
{
    debugfs_remove_recursive(dir);
}

static void monster_debugfs_init(struct monster_abra_data *data)
{
    struct dentry *dir = debugfs_create_dir(DRIVER_NAME, NULL);

    debugfs_create_file("ec_regs", 0400, dir, data, &monster_ec_regs_fops);

    if (devm_add_action_or_reset(&data->wdev->dev, monster_debugfs_remove, dir))
        dev_warn(&data->wdev->dev, "debugfs cleanup registration failed\n");
}

/* -------------------------------------------------------------------------- */
/* WMI DRIVER                                                                 */
/* -------------------------------------------------------------------------- */

static int monster_probe(struct wmi_device *wdev,
                         const void *context)
{
    const char *vendor;
    const char *product;

    struct monster_abra_data *data;
    struct device *hwmon_dev;

    int ret;

    vendor = dmi_get_system_info(DMI_SYS_VENDOR);
    product = dmi_get_system_info(DMI_PRODUCT_NAME);

    if (!vendor || !product)
        return -ENODEV;

    if (strcmp(vendor, "MONSTER") ||
        strcmp(product, "ABRA A5 V15.5"))
        return -ENODEV;

    data = devm_kzalloc(
        &wdev->dev,
        sizeof(*data),
        GFP_KERNEL
    );

    if (!data)
        return -ENOMEM;

    data->wdev = wdev;
    mutex_init(&data->lock);
    mutex_init(&data->cache_lock);
    spin_lock_init(&data->mode_lock);

    dev_set_drvdata(&wdev->dev, data);

    hwmon_dev = devm_hwmon_device_register_with_info(
        &wdev->dev,
        "monster_abra",
        data,
        &monster_chip_info,
        NULL
    );

    if (IS_ERR(hwmon_dev))
        return PTR_ERR(hwmon_dev);

    ret = monster_register_keyboard_led(data);

    if (ret)
        dev_warn(
            &wdev->dev,
            "RGB keyboard registration failed: %d\n",
            ret
        );
    else
        data->kbd_led_registered = true;


    ret = monster_controls_init(data);
    if (ret) {
        dev_err(&wdev->dev,
                "Failed to create control sysfs group: %d\n",
                ret);
        return ret;
    }

    ret = monster_platform_profile_init(data);
    if (ret)
        dev_warn(&wdev->dev,
                 "platform_profile registration failed: %d\n", ret);

    monster_debugfs_init(data);

    mutex_lock(&monster_active_lock);
    monster_active = data;
    mutex_unlock(&monster_active_lock);

    dev_info(
        &wdev->dev,
        "Monster Abra A5 V15.5 driver loaded\n"
    );

    return 0;
}

static const struct wmi_device_id monster_wmi_ids[] = {
    { UNIWILL_GUID, NULL },
    { }
};

MODULE_DEVICE_TABLE(wmi, monster_wmi_ids);

static struct wmi_driver monster_wmi_driver = {
    .driver = {
        .name = DRIVER_NAME,
    },
    .id_table = monster_wmi_ids,
    .probe = monster_probe,
    .remove = monster_remove,
};

/* -------------------------------------------------------------------------- */
/* WMI EVENTS                                                                 */
/* -------------------------------------------------------------------------- */

/*
 * Hotkey/OSD events (fan button, touchpad toggle, keyboard backlight, ...)
 * arrive on a separate Uniwill WMI GUID. For now we only log them so the
 * event codes of this model can be mapped.
 */
#define UNIWILL_OSD_SUPER_KEY_DISABLE        0x40
#define UNIWILL_OSD_SUPER_KEY_ENABLE         0x41
#define UNIWILL_OSD_SUPER_KEY_STATE_CHANGED  0xA5
#define UNIWILL_OSD_KB_LED_LEVEL0  0x3B
#define UNIWILL_OSD_KB_LED_LEVEL4  0x3F
#define KB_LED_LEVELS              4

/*
 * The EC already changed the backlight. Sync the LED core's brightness so
 * later color writes keep the user's level, and notify userspace so the
 * desktop can show its keyboard brightness OSD.
 */
static void monster_kbd_level_changed(unsigned int level)
{
    struct led_classdev *cdev;
    unsigned int brightness;

    mutex_lock(&monster_active_lock);

    if (monster_active && monster_active->kbd_led_registered) {
        cdev = &monster_active->mc_cdev.led_cdev;
        brightness = DIV_ROUND_CLOSEST(level * cdev->max_brightness,
                                       KB_LED_LEVELS);
        cdev->brightness = brightness;
        led_classdev_notify_brightness_hw_changed(cdev, brightness);
    }

    mutex_unlock(&monster_active_lock);
}

/* The Fn hotkey toggled the Windows key lock inside the EC */
static void monster_super_key_changed(void)
{
    mutex_lock(&monster_active_lock);
    if (monster_active)
        sysfs_notify(&monster_active->wdev->dev.kobj, "control", "super_key_lock");
    mutex_unlock(&monster_active_lock);
}

static void monster_events_notify(struct wmi_device *wdev,
                                  union acpi_object *obj)
{
    u64 event;

    if (obj->type == ACPI_TYPE_INTEGER) {
        event = obj->integer.value;

        if (event >= UNIWILL_OSD_KB_LED_LEVEL0 &&
            event <= UNIWILL_OSD_KB_LED_LEVEL4) {
            monster_kbd_level_changed(event - UNIWILL_OSD_KB_LED_LEVEL0);
            return;
        }

        if (event == UNIWILL_OSD_SUPER_KEY_DISABLE ||
            event == UNIWILL_OSD_SUPER_KEY_ENABLE ||
            event == UNIWILL_OSD_SUPER_KEY_STATE_CHANGED) {
            monster_super_key_changed();
            return;
        }

        dev_dbg(&wdev->dev, "WMI event 0x%02llx\n", event);
        return;
    }

    if (obj->type == ACPI_TYPE_BUFFER) {
        dev_info(&wdev->dev, "WMI event buffer (%u bytes): %*ph\n",
                 obj->buffer.length,
                 (int)min_t(u32, obj->buffer.length, 32),
                 obj->buffer.pointer);
        return;
    }

    dev_info(&wdev->dev, "WMI event of unexpected ACPI type %u\n", obj->type);
}

static int monster_events_probe(struct wmi_device *wdev, const void *context)
{
    const char *vendor = dmi_get_system_info(DMI_SYS_VENDOR);
    const char *product = dmi_get_system_info(DMI_PRODUCT_NAME);

    /* This GUID is a copy of the Windows WMI sample, so match DMI too. */
    if (!vendor || !product ||
        strcmp(vendor, "MONSTER") || strcmp(product, "ABRA A5 V15.5"))
        return -ENODEV;

    dev_info(&wdev->dev, "listening for hotkey events\n");
    return 0;
}

static const struct wmi_device_id monster_event_ids[] = {
    { UNIWILL_EVENT_GUID, NULL },
    { }
};

static struct wmi_driver monster_events_driver = {
    .driver = {
        .name = DRIVER_NAME "_events",
    },
    .id_table = monster_event_ids,
    .probe = monster_events_probe,
    .notify = monster_events_notify,
};

static int __init monster_init(void)
{
    int ret;

    ret = wmi_driver_register(&monster_wmi_driver);
    if (ret)
        return ret;

    ret = wmi_driver_register(&monster_events_driver);
    if (ret) {
        wmi_driver_unregister(&monster_wmi_driver);
        return ret;
    }

    return 0;
}

static void __exit monster_exit(void)
{
    wmi_driver_unregister(&monster_events_driver);
    wmi_driver_unregister(&monster_wmi_driver);
}

module_init(monster_init);
module_exit(monster_exit);

MODULE_AUTHOR("Snowy / Monster Abra Linux project");
MODULE_DESCRIPTION("Monster Abra A5 V15.5 hwmon + RGB keyboard driver");
MODULE_LICENSE("GPL");
