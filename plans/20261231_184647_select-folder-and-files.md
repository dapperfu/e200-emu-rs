# Select a build folder and files in the browser laboratory

Prompt: The GUI should have a "Select Folder..." and "Select files...", Select folder should have the user select the build folder. (So lldb has source code and all) Select files will let the user select the .elf and any additional files like a2l and dbc.

## What exists

The GUI is the page in `web/`. **Load ELF** takes one file. The source view asks for each source file by name, because an ELF file names its sources but does not hold their text.

## Design

- **Select Folder...** is a file input with `webkitdirectory`, which all current browsers have. The page keeps the list and reads a file only when the source view needs it.
- The source view compares the path in the debug information with the paths in the folder from the end. The file with the most equal parts wins. If several are equally good, the page says so and shows none.
- **Select files...** takes several files. The one that starts with the ELF signature is loaded as the program. The others are kept and listed by name.
- `web/js/files.js` holds the files and the search, without a page, so that Node.js can test it.

## TODO

- [x] Save this plan
- [x] Add the requirements WEB-016 and WEB-017
- [x] Add the file store with the source search and its tests
- [x] Put both buttons on the page and use the store in the source view
- [x] Describe the buttons

## Questions

Answered with an assumption, until the user says otherwise:

1. Which GUI is meant? The browser laboratory. The project has no other one.
2. Does LLDB itself get the folder? No. A page cannot start or configure a debugger on the computer. The folder serves the source view of the page. LLDB finds sources by the paths in the ELF file or by `target.source-map`.
3. Does the folder also load an ELF file? No. A build folder can hold many, so the program comes from **Select files...**.
4. What do A2L and DBC files do? They are kept and listed. No view reads them yet, and the page says so.
5. What if two ELF files are selected? The page refuses the selection and names them.
6. How is an ELF file recognized? By its first four bytes, because `.out`, `.axf` and names without an ending are common.
7. What if the selection has no ELF file? The loaded program stays, and the files are added.
8. Do later selections replace earlier ones? A new folder replaces the old one. A file replaces only one of the same name.
9. What if the sources are outside the build folder? They are not found. Select the folder above, or add the files.
10. What if a file changes on disk after the selection? Text that was already shown stays. Select the folder again to read the new text.
11. Do the files survive **Create**? Yes. Only the program is gone, as before.
12. Does **Load ELF** stay? No. **Select files...** does the same and more. Dropping files on the page works like it.
