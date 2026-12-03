'use strict';
const { contextBridge, ipcRenderer } = require('electron');
contextBridge.exposeInMainWorld('launcher', {
  list: () => ipcRenderer.invoke('launcher-list'),
  open: (id) => ipcRenderer.invoke('launcher-open', id),
});
