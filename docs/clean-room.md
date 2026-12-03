# Clean-room policy

OpenPotato must not contain code, binaries, drivers, logos, or UI assets from VB-Audio
or VoiceMeeter.

Allowed sources:
- Public documentation: the VBAN protocol description and VoiceMeeter's published user
  guide and remote-API documentation.
- Black-box observation of the installed application: what it does on screen and what
  routes to what. Do not disassemble, decompile, or trace its binaries or drivers.
- Our own design (see `DESIGN.md`).

Interop-only reading of a file format is allowed (for example, a preset file the user
exported themselves), and it must be documented from the observed file, not from the
program's code.

Names: do not use "VoiceMeeter", "VB-Audio", "Potato", or their logos in the product
name, binaries, or UI. The working name "OpenPotato" is internal and must be replaced
before a public release.

Contributors who have read VB-Audio internals must not write the matching
implementation. Note this in the pull request when it applies.
