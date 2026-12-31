# eventfull_v4l2_sys

The unsafe part of `eventfull_camera_v4l2`, and all of it: the calls of a Video4Linux driver over plain bytes, and its frame buffers mapped and lent one at a time.

- `Device::call` makes one of `Call`'s calls, none of which takes a pointer from its bytes. The buffer calls are `Queue`'s alone.
- `Queue` maps the driver's buffers; `Filled` borrows it, so a frame cannot be read after its buffer went back or was unmapped. Its length is what was mapped, never what the driver says it used.
- `layout` has the structures of `linux/videodev2.h` for their sizes and places. Const asserts compare them and the call numbers with a C compiler's.

It uses `rustix`, no C and no generated bindings. The layouts are those of 64-bit Linux; elsewhere the crate holds only them.
