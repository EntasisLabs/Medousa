/** Open Folder…: the system picker when this machine is the workshop, else its disk. */

import { folderEditor } from "$lib/stores/folderEditor.svelte";
import { pickExternalFolder } from "$lib/utils/externalDeskApi";
import { isCoLocatedWorkshop } from "$lib/utils/workshopLocality";

export const folderPicker = $state({ browsing: false });

export async function openFolderPicker() {
  if (!isCoLocatedWorkshop()) {
    folderPicker.browsing = true;
    return;
  }
  const path = await pickExternalFolder("Open Folder");
  if (path) await folderEditor.openFolder(path);
}
