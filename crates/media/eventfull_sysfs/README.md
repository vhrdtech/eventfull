# eventfull_sysfs

What sysfs tells of a device, for eventfull's Linux capture backends: `usb` reads its USB ids, serial and port, `module` the kernel module driving it, `text` any small file of the kernel's with a bound.

Every function takes a path, so tests read a scratch folder laid out as `/sys`. No device is opened.
