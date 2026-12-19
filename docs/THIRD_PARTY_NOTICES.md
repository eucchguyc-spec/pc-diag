# Third-party notices for the full pc-diag distribution

## PawnIO Setup 2.2.0

Copyright © 2026 namazso <admin@namazso.eu>. All rights reserved.

[PawnIO Setup 2.2.0](https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0)
is included unmodified as `redist/PawnIO_setup.exe` under the publisher's
permission to redistribute the unmodified installer. The official binary
edition is proprietary. Its installer displays the applicable terms. Running
it is optional. The driver and DLL are installed by the official installer.

The publisher supplies PawnIO as is, disclaims express and implied warranties
and accepts no liability for damage arising from its use. Use it at your own
risk. See the [publisher's licensing notes](https://github.com/namazso/PawnIO.Modules/wiki/Using-PawnIO-Modules#licensing-considerations).

## PawnIO.Modules 0.2.12

pc-diag uses the following unmodified [PawnIO modules](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12)
for optional hardware telemetry. These modules and their use are covered by
the GNU Lesser General Public License, version 2.1 or any later version at
your option. See [COPYING-Modules.txt](COPYING-Modules.txt) for the full text.

| Modules | Copyright |
| --- | --- |
| `AMDFamily17.bin`, `IntelMSR.bin`, `RyzenSMU.bin` | © 2025 namazso <admin@namazso.eu> |
| `LpcIO.bin` | © 2023 namazso <admin@namazso.eu> |
| `SmbusI801.bin`, `SmbusPIIX4.bin` | © 2025 Steve-Tech <me@stevetech.au> |

The modules are distributed without warranty, including any implied warranty
of merchantability or fitness for a particular purpose. See sections 15 and
16 of the license for the full warranty and liability provisions. The rights
reserved for pc-diag do not restrict your rights to these modules.

### Source and replacement

[PawnIO.Modules-0.2.12-source.zip](PawnIO.Modules-0.2.12-source.zip) contains
the corresponding source, headers, original build scripts and license files
from [tag 0.2.12](https://github.com/namazso/PawnIO.Modules/tree/0.2.12),
[commit 40a95f0c812b09f78e05b2d5aa4614cbcef67b0a](https://github.com/namazso/PawnIO.Modules/tree/40a95f0c812b09f78e05b2d5aa4614cbcef67b0a).
All supplied source files retain the upstream copyright and license notices.
The PawnIO headers marked 0BSD are © 2025 namazso. Their permissions and
disclaimers appear in each header. Other source files retain their respective
authors' terms.

Build instructions are in `.github/workflows/ci.yml` and `.vscode/tasks.json`
in the source archive. To run the original Linux workflow, obtain the separate
Pawn compiler packages from the [upstream _pawn directory](https://github.com/namazso/PawnIO.Modules/tree/40a95f0c812b09f78e05b2d5aa4614cbcef67b0a/_pawn)
and place them in `_pawn/` as referenced by the workflow. The source archive
omits those two RPMs. Compiling source does not create a publisher signature.

pc-diag reads the modules at runtime. To replace one, close the sensor
session and install a compatible module with the same filename under
`drivers/pawnio/`. Reconnect to use the replacement. The optional strict hash
setting can be disabled. The official driver applies its own signature and
interface requirements independently. See the pc-diag LICENSE for the
permissions to modify the application for personal use and debug those changes.
