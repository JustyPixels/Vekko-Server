# ADR-007 · Experimental group media

Accepted on the experimental branch only. This updates ADR-005 for that branch.

Keep direct WebRTC for small calls. Use the embedded vox-sfu crate with str0m for community voice and group upgrades. The authenticated gateway carries signaling. The client uses browser media tracks for both paths and one microphone gate. The desktop has no LiveKit SDK. The server uses only str0m for SFU sessions. The former external SFU option is removed. Upgrade server and clients together.

This removes a separate media service from the experimental installation. Operators must route UDP 7884 to the server and advertise a reachable address. Media and signaling share a process and a failure boundary. Multi-host operation has not been validated. See the [acceptance checklist](../../development/experimental-reliability.md).
