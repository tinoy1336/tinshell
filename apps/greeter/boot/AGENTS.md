# AGENTS.md — the boot screen

The passphrase screen drawn between the firmware and the greeter. It runs from the
initramfs: dracut carries it into every boot image, systemd starts it as
`tinshell-splash.service` before the root volume is asked for, and it owns the
panel until the boot switches root.

## Files

`grep`able layout: `tinshell-splash.c` is the program — C, no toolkit and no
library — with `config.defaults.json` and `config.schema.ts` as its settings,
`module-setup.sh` as the dracut module, `tinshell-splash.service` and
`tinshell-splash-fallback.service` as the units, `50-tinshell-splash.conf` and
`zz-tinshell-splash.conf` as the dracut configuration, and `tinshell-boot-refresh`
as the one build step.

`tinshell-boot-refresh` paints the images at the pixel size the panel draws them,
because the boot image has neither an image decoder nor a toolkit and nothing is
resampled at boot. It reduces them to raw RGBA beside the program, compiles the
program static into the dracut module, and then rebuilds the initramfs, the
unified kernel image and the menu. A missing program or a missing image fails the
image build rather than producing a boot with no passphrase screen.

`apps/greeter/install.sh` installs the files at
`/usr/lib/dracut/modules.d/80tinshell-splash/`,
`/usr/lib/systemd/system/tinshell-splash{,-fallback}.service`,
`/etc/dracut.conf.d/` and `/usr/local/src/tinshell-splash/`, plus
`/usr/local/sbin/tinshell-boot-refresh`, and then runs the refresh. `--no-boot`
skips all of it.

## Config

The settings are declared like every other app's: `config.schema.ts` is the
TypeBox source, `config.schema.json` is generated from it, and
`config.defaults.json` carries the values. Every key is baked.
`tinshell-boot-refresh` reads the defaults, paints at those sizes and compiles the
program with those timings and positions, so nothing here is read after the images
are built.

The images and colours are not in this tree. The mark is the distribution's
artwork and the palette is the machine's, so both come from the machine's own
declaration, and the refresh refuses to run when either is missing rather than
shipping a splash drawn in defaults.

## Why it is drawn this way

The firmware leaves its own frame on the panel. The program paints that same frame
into the buffer it draws, commits the buffer, and only then adds the passphrase
well. A program that only writes to `/dev/fb0` without committing draws into memory
the display is not scanning, which is a passphrase typed blind.

The commit runs on `simpledrm`, which maps the firmware's framebuffer and copies
the picture into it: it programs no display controller and cannot blank the panel.
`amdgpu` is the driver on this hardware that can, so `zz-tinshell-splash.conf` keeps
it out of every boot image with a bare `force_drivers=` plus
`omit_drivers+=" amdgpu "`. It stays in the real root and udev loads it after the
root volume is unlocked, which is why the commit is a memory copy rather than a
mode set.

Every commit is checked. A refused commit, an unexpected driver or a missing image
hands the console to systemd's text prompt instead of drawing into a surface nobody
scans.

The console stays in graphics mode for the program's lifetime, so nothing paints
over the picture. The program answers the unlock's own request from
`/run/systemd/ask-password` and draws one dot per typed character.

## When it draws

One thing at a time, in the same box. The passphrase field fades in ten steps, a
tenth of the picture each, sixty milliseconds apart, and no mark is on screen while
it is up. The field leaves only when a passphrase is accepted, which the program
reads from the root volume's device appearing (`rd.luks.name=…=cryptroot`). A
refused answer is followed by another question within seconds, and the field has to
be there for it.

On acceptance the field is replaced by the mark in a single refresh: the pixels the
field covered are put back, the mark is drawn where the field was, and one commit
shows the result, so the screen never carries half of each. The mark is never saved
or restored — it is what the program leaves behind, and the teardown keeps it by
restoring nothing but the field.

There is no animation on that path and no second phase, because there is nowhere for
one to run: the answer reaches cryptsetup, the volume activates and systemd stops
the unit at the switch of root within a few hundred milliseconds. Everything after
the reveal is cut off by the boot, and until the graphics driver initialises and
greetd paints, no process owns the display.

## Verifying it shipped

Both images carry their own copy of the program, so check the contents rather than
the install:

```sh
sudo lsinitrd /boot/initramfs-linux.img | grep -oE '(usr/libexec/tinshell-splash/[a-z.-]*|sysinit.target.wants/tinshell-splash[a-z-]*\.service)' | sort -u
sudo sh -c 'objcopy -O binary --only-section=.initrd /efi/EFI/Linux/arch.efi /tmp/uki.img'
sudo lsinitrd /tmp/uki.img | grep -cE 'tinshell-splash'
```

The program logs one line per stage to the boot journal under the
`tinshell-splash` prefix: the driver behind `fb0`, the framebuffer geometry, the
display commit and the frame asset. A failure names itself there instead of showing
as a frozen picture.

`systemd.mask=tinshell-splash.service` on the kernel command line makes the
fallback unit ask for the passphrase on the text console.
