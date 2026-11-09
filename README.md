# Rustcraft

Client Minecraft Java **26.2** écrit en Rust, pour Android (tablette) et PC.
Usage strictement privé : rien du jeu n'est inclus ni redistribué. Au premier
lancement, l'appli télécharge le `client.jar` officiel chez Mojang et y lit
les textures, modèles et polices.

## Ce qui marche (phase 1)

- Connexion à un serveur Paper/vanilla 26.2 : compte Microsoft (connexion par
  code, comme sur console) ou pseudo hors ligne.
- Rendu des chunks avec les vraies textures et modèles de blocs (blockstates,
  multipart, rotations), eau et lave, occlusion ambiante, brouillard.
- Resource packs : déposer les `.zip` dans `resourcepacks/` du dossier de
  l'appli (Android : `Android/data/fr.multiverse.rustcraft/files/resourcepacks`).
- Déplacements, saut, accroupi, sprint, casser (appui long), poser/utiliser
  (appui court), barre d'objets, chat (clavier AZERTY à l'écran).
- Contrôles tactiles façon Bedrock (croix directionnelle, boutons) + clavier
  et souris (ZQSD/WASD selon la disposition, Espace, Maj, Ctrl, T, 1-9).

## Construire

La CI GitHub Actions produit l'APK (`apk`) et des captures de test contre un
Paper 26.2 (`captures`). En local : `cargo run` (nightly, requis par azalea).

Basé sur [azalea](https://github.com/azalea-rs/azalea) (protocole, physique),
[wgpu](https://wgpu.rs) et [winit](https://github.com/rust-windowing/winit).
