-- Greeter compositor configuration for the pre-login screen.

hl.config({
    input = {
        kb_layout = "us",
        touchpad = {
            tap_to_click = true,
            natural_scroll = true,
        },
    },
    general = {
        gaps_out = 0,
        gaps_in = 0,
        border_size = 0,
    },
    decoration = {
        rounding = 0,
        shadow = {
            enabled = false,
        },
        blur = {
            enabled = true,
            size = 3,
            passes = 3,
            new_optimizations = true,
        },
    },
    cursor = {
        no_hardware_cursors = false,
        hide_on_touch = true,
        hide_on_tablet = true,
        hide_on_key_press = false,
        inactive_timeout = 0,
    },
    debug = {
        enable_stdout_logs = false,
    },
})

hl.layer_rule({ match = { namespace = "greeter" }, blur = true, ignore_alpha = 0.2 })

local brightnessStep = "5%"
hl.bind("XF86MonBrightnessUp", hl.dsp.exec_cmd("/usr/bin/brightnessctl set " .. brightnessStep .. "+"), { repeating = true })
hl.bind("XF86MonBrightnessDown", hl.dsp.exec_cmd("/usr/bin/brightnessctl set " .. brightnessStep .. "-"), { repeating = true })

hl.on("hyprland.start", function()
    hl.exec_cmd("/bin/sh -c 'awww-daemon >/tmp/greeter-awww.log 2>&1 & for i in 1 2 3 4 5 6 7 8 9 10; do awww img /etc/greetd/tinshell-greeter/wallpaper.png --transition-type none && break; sleep 0.2; done'")
    hl.exec_cmd("/bin/sh -c '/etc/greetd/tinshell-greeter.sh'")
end)
