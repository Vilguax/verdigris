# Verdigris

Serveur Minecraft Java Edition écrit en Rust. Seul le serveur change : les joueurs se connectent avec le client Java vanilla, sans mod.

Version visée : **Minecraft 26.3**, protocole **777**.

## État

Un client 26.3 vanilla :

- voit le serveur dans sa liste multijoueur (MOTD, version, joueurs, ping) ;
- se connecte en mode offline, avec compression zlib ;
- reçoit les 32 registres synchronisés et les tags, puis entre en play ;
- apparaît sur un monde au relief vanilla (ou plat selon la configuration), reçoit ses chunks autour de lui et les voit se charger ou s'oublier quand il se déplace ;
- casse et pose des blocs à portée ; en survie, la casse prend le temps de l'outil et l'use, les autres joueurs voient les fissures et le butin tombe au sol ; Efficacité, Fortune, Toucher de soie et Affinité aquatique agissent ;
- trouve dans les donjons et les puits du désert les coffres, générateurs et sables suspects de vanilla ; un coffre se remplit à la première ouverture ou à la casse, avec les mêmes objets aux mêmes cases (les générateurs montrent leur créature sans la faire apparaître, la brosse manque) ;
- a de la vie, de la faim et de la saturation : chutes, noyade, suffocation, lave, feu et vide blessent, un joueur bien nourri se soigne, la mort jette l'inventaire au sol avec une part de l'expérience et le bouton Réapparaître remet en jeu ;
- croise des vaches, cochons, moutons et poules, posés avec le terrain comme en vanilla ou nés plus tard dans l'herbe, chacun avec sa variante ; ils restent là après un redémarrage, et leurs œufs d'apparition marchent ; un joueur les nourrit et voit naître un petit, trait les vaches, tond et teint les moutons, selle les cochons (sans encore les monter) ;
- voit des zombies, des araignées, des creepers et des squelettes naître la nuit et dans le noir, aux mêmes conditions de lumière, de distance et de nombre qu'en vanilla ; ils partent en paisible, et le message de mort les nomme. Les zombies arrivent équipés, poursuivent et frappent le joueur, brûlent au soleil, appellent des renforts et cassent les portes en difficile, ramassent des objets ; les araignées bondissent, grimpent aux murs, ignorent les toiles et se calment au jour ; les creepers s'approchent, sifflent et explosent, ou s'allument au briquet ; les squelettes gardent leurs distances et tirent à l'arc, avec les flèches qu'ils tiennent, et cherchent l'ombre quand ils brûlent ;
- tire à l'arc et à l'arbalète, en survie comme en créatif : même vitesse, mêmes munitions prises dans le même ordre et même usure que vanilla, avec Puissance, Frappe, Flamme, Infinité, Charge rapide, Tirs multiples et Perforation ; les autres joueurs voient le bras levé, la flèche et l'arbalète chargée, qui le reste après une reconnexion (les flèches à effet et lumineuses volent sans agir, les fusées ne se tirent pas) ;
- peut souffler des créatures avec de la TNT : elles sont blessées, repoussées, et leur mort lui rapporte butin et expérience ;
- gagne de l'expérience : les minerais et les générateurs de monstres lâchent des orbes qui volent vers lui, et `/experience` (ou `/xp`) en donne, en fixe et en lit ; la barre est gardée d'une session à l'autre ;
- utilise la molette (`pick_item_from_block`, 0x24) : l'objet correspondant à l'état du bloc visé est recherché dans l'inventaire principal suivi (36 cases, index 0 à 8 pour la barre, 9 à 35 pour la réserve) ; selon le cas la case choisie change, une occurrence en réserve est échangée, ou l'objet est ajouté en créatif, puis le serveur émet les `container_set_slot` (0x14) utiles dans l'ordre croissant des index avec un compteur d'état par joueur, suivis d'un `set_held_slot` (0x6B) ;
- met à jour son inventaire en créatif via `set_creative_mode_slot` pour les cases menu 9 à 44 ;
- voit la liste des joueurs (touche Tab) : à l'entrée, chaque joueur reçoit une mise à jour unique contenant tous les joueurs présents, et les joueurs déjà connectés reçoivent l'ajout du nouveau ; à chaque départ (propre ou interrompu), les joueurs restants reçoivent la suppression du partant. L'en-tête affiche le MOTD, le pied `joueurs_en_ligne/maximum`. La latence mesurée par le keep alive est diffusée à tous toutes les 30 secondes, et un changement de mode de jeu est diffusé immédiatement avec l'action correspondante seule.

Hors périmètre pour le choix de bloc : le booléen `include_data` et les entités de bloc (lus puis ignorés), `pick_item_from_entity`, l'inventaire de survie côté serveur, l'armure et la main secondaire, les menus et conteneurs. Plus largement : le chat signé, les entités et les plugins ne sont pas implémentés.

Hors périmètre de la liste Tab : les entités des autres joueurs dans le monde, les skins et propriétés signées, le chat et son initialisation, le nom d'affichage personnalisé.

## Lancer

```sh
cargo run --release
```

Le serveur écoute sur `0.0.0.0:25565`. Dans le client, ajoutez le serveur `127.0.0.1` (préférez l'IPv4 à `localhost`).

L'adresse d'écoute vient de `server.properties` ; un argument la remplace : `cargo run --release -- 127.0.0.1:25580`.

Les logs se règlent avec `VERDIGRIS_LOG`, en syntaxe `EnvFilter` de `tracing` :

```sh
VERDIGRIS_LOG=debug cargo run --release
```

Le niveau par défaut est `info`. `debug` liste chaque paquet reçu et émis.

## Configuration

**La liste blanche est active par défaut** : sans la clé `white-list=false` dans `server.properties`, seuls les joueurs de `whitelist.json` et les opérateurs entrent. Sur un serveur neuf, `VERDIGRIS_OPS=MonPseudo` désigne le premier opérateur. **Le mode de jeu par défaut est la survie** (`gamemode=creative` pour le créatif).

Au premier démarrage, le serveur crée `server.properties` dans le répertoire courant, au format vanilla. Aux démarrages suivants il ajoute les clés manquantes et laisse le reste intact : clés inconnues, ordre et commentaires. Une valeur illisible donne un avertissement et la valeur par défaut. Le journal de démarrage liste chaque valeur effective et sa source (environnement, fichier ou défaut) ; le mot de passe RCON y est masqué.

| Clé | Défaut | Effet |
|---|---|---|
| `server-ip`, `server-port` | vide, `25565` | Adresse d'écoute |
| `motd`, `max-players` | `A Minecraft Server`, `20` | Liste multijoueur et liste Tab |
| `gamemode`, `force-gamemode` | `survival`, `false` | Mode d'un nouveau joueur ; imposé à chaque arrivée avec `force-gamemode=true` |
| `difficulty` | `normal` | `peaceful`, `easy`, `normal` ou `hard` ; `/difficulty` la change jusqu'au prochain démarrage |
| `level-name` | `world` | Dossier du monde |
| `level-seed` | vide (`20261029`) | Graine ; un texte est converti comme en vanilla |
| `level-type` | `minecraft:normal` | `minecraft:normal` (relief vanilla) ou `minecraft:flat` ; autre valeur refusée |
| `view-distance`, `simulation-distance` | `10`, `10` | Distances en chunks, 32 au plus. Un joueur reçoit la distance de vue demandée par son client, sans dépasser celle du serveur |
| `white-list`, `enforce-whitelist` | `true`, `false` | Liste blanche |
| `op-permission-level` | `4` | Niveau donné aux opérateurs |
| `network-compression-threshold` | `256` | Seuil de compression ; une valeur négative la désactive de fait |
| `enable-rcon`, `rcon.port`, `rcon.password`, `broadcast-rcon-to-ops` | `false`, `25575`, vide, `true` | Administration à distance |
| `online-mode` | `true` | Connexion chiffrée et compte de chaque joueur vérifié |
| `verdigris-encrypt-offline` | `false` | Chiffre aussi les connexions hors ligne, sans rien vérifier |
| `verdigris-pending-per-address` | `32` | Connexions en attente d'entrer en jeu acceptées par adresse (réseau /64 en IPv6) ; les suivantes sont fermées. `0` enlève la limite, utile derrière un proxy très fréquenté |
| `prevent-proxy-connections` | `false` | Fait aussi vérifier l'adresse du joueur |
| `session-server-url`, `profile-server-url` | services officiels | Serveurs qui vérifient les comptes et donnent l'UUID d'un nom |
| `enforce-secure-profile` | `true` | Lue et journalisée, sans effet pour l'instant : le chat n'est pas signé |

Les variables d'environnement `VERDIGRIS_GAMEMODE`, `VERDIGRIS_DIFFICULTY`, `VERDIGRIS_WORLD`, `VERDIGRIS_SEED` et `VERDIGRIS_GENERATOR` priment sur `gamemode`, `difficulty`, `level-name`, `level-seed` et `level-type`. `VERDIGRIS_OPS` (pseudos séparés par des virgules) et `VERDIGRIS_DEFAULT_PERMISSION` (niveau des autres joueurs, `0` par défaut) n'ont pas d'équivalent dans le fichier.

Les opérateurs durables sont dans `ops.json`, au format vanilla : un joueur prend le `level` de son entrée (0 à 4), sinon `op-permission-level` s'il est dans `VERDIGRIS_OPS`, sinon le niveau par défaut. Une modification à la main est prise en compte au redémarrage (`/whitelist reload` relit `whitelist.json` sans redémarrer). `usercache.json` retient un mois les pseudos déjà venus et leur UUID.

Avant d'entrer, un joueur passe les contrôles de vanilla dans le même ordre : `banned-players.json`, liste blanche (`whitelist.json`, opérateurs exemptés), `banned-ips.json`, puis `max-players` (exempté si son entrée d'opérateur porte `bypassesPlayerLimit`). Un pseudo déjà connecté est remplacé par la nouvelle connexion, qui reprend sa position. En mode en ligne ces listes suivent l'UUID vérifié ; avec `online-mode=false` elles protègent un pseudo, pas une identité.

Un opérateur de niveau 3 gère ces fichiers en jeu, avec les commandes vanilla : `/op`, `/deop`, `/ban`, `/ban-ip`, `/pardon`, `/pardon-ip`, `/banlist` et `/whitelist on|off|list|reload|add|remove`. Chaque changement est écrit aussitôt, y compris `white-list` dans `server.properties`, et annoncé aux autres opérateurs connectés. Un joueur jamais venu est accepté : son UUID vient du service de profils en mode en ligne, sinon il est calculé depuis le nom tel que tapé, donc avec ses majuscules.

`/kick <joueur> [raison]` demande aussi le niveau 3. Au niveau 4 : `/save-all` écrit tout de suite les chunks modifiés et les joueurs connectés, `/save-off` suspend l'écriture périodique des chunks jusqu'à `/save-on` (les joueurs restent sauvegardés, comme en vanilla, et l'arrêt écrit toujours tout), `/stop` prévient les joueurs, sauvegarde et termine le processus avec le code 0.

Le niveau 2 donne `/gamemode`, `/give` (composants d'objet compris), `/tp`, `/kill`, `/xp`, `/time`, `/weather`, `/gamerule`, `/setworldspawn`, `/spawnpoint`, `/difficulty`, `/defaultgamemode`, `/seed` et `/say` ; tout joueur a `/help`, `/list`, `/me` et `/msg`. Les cibles acceptent les sélecteurs de vanilla (`@e[type=cow,distance=..10]`) ; les réponses et la complétion sont celles du jeu.

### Administration à distance (RCON)

`enable-rcon=true` avec un `rcon.password` non vide ouvre le protocole RCON habituel sur `rcon.port` et `server-ip` ; sans mot de passe l'accès reste fermé et le journal le signale. Toutes les commandes sont acceptées au niveau 4, avec ou sans `/`, et la réponse est en anglais comme celle de vanilla. `broadcast-rcon-to-ops=false` évite d'annoncer ces commandes aux opérateurs en jeu. Le mot de passe et les commandes passent en clair : gardez `rcon.port` sur la machine ou derrière un tunnel.

### Mode en ligne et hors ligne

Le journal de démarrage dit quel mode est actif.

- **En ligne** (`online-mode=true`, par défaut) : chaque joueur doit avoir un compte Minecraft valide, vérifié à l'entrée. Si la vérification échoue, y compris parce que le serveur de sessions est en panne, l'entrée est refusée.
- **Hors ligne** (`online-mode=false`) : aucun compte n'est vérifié. N'importe qui peut entrer sous le pseudo d'un joueur autorisé ou d'un opérateur, la liste blanche n'y change rien. Réservez ce mode à un réseau de confiance ; le serveur le rappelle par un avertissement à chaque démarrage.

**Changer de mode change l'identité de tous les joueurs.** Un monde joué hors ligne puis passé en ligne garde ses constructions, mais chaque joueur revient avec un inventaire vide, et les opérateurs, la liste blanche et les bans posés avant ne s'appliquent plus. Le serveur l'annonce au démarrage s'il trouve d'anciens joueurs. Refaites `/op`, `/whitelist add` et `/ban` après le changement. Pour rendre son inventaire à un joueur, arrêtez le serveur et renommez son ancien fichier de `<monde>/players/data` avec son nouvel UUID (écrit dans le journal quand il se connecte), à la place du fichier créé à cette occasion. Pour garder un serveur existant comme avant, écrivez `online-mode=false`.

Qui contrôle `session-server-url` décide de l'identité des joueurs : gardez une adresse `https` de confiance.

## Génération du monde

Deux générateurs sont disponibles, choisis au démarrage par `level-type` et `level-seed`, ou par variables d'environnement :

- `VERDIGRIS_GENERATOR` : `noise` (défaut) pour le relief vanilla 26.3, ou `flat` pour l'ancien monde plat historique. Toute autre valeur refuse le démarrage.
- `VERDIGRIS_SEED` : graine entière i64 (défaut `20261029`). Une valeur non entière refuse le démarrage.

```sh
VERDIGRIS_GENERATOR=noise VERDIGRIS_SEED=20261029 cargo run --release
```

En mode `noise`, un générateur est construit une seule fois par graine et partagé entre toutes les tâches ; `final_density` est évaluée une seule fois en mode volume sur 16 × 384 × 16 blocs par chunk. Un bloc est pierre si la densité finale est strictement positive, sinon lave sous `y = −54`, eau sous `y = 63`, air au-dessus. Le serveur ajoute uniquement la bedrock à `y = −64`, puis dérive heightmaps et lumière du ciel. Le point d'apparition se place au-dessus du plus haut bloc solide de la colonne `(0, 0)`. La génération d'un chunk s'exécute hors des tâches réseau (`spawn_blocking`) et le temps moyen de génération par chunk est journalisé toutes les 30 secondes.

Au premier démarrage d'un dossier de monde, un fichier `level.json` (`{ generator, seed, game_version }`) est écrit à la racine du monde. Aux démarrages suivants, le générateur et la graine demandés doivent correspondre à ceux stockés, sinon le serveur refuse de démarrer avec un message indiquant la valeur stockée et la valeur demandée. `game_version` est informatif et ne bloque pas.

## Persistance des chunks

Les chunks modifiés (blocs posés ou cassés) sont sauvegardés sur disque dans un format maison versionné, puis rechargés à l'identique au redémarrage.

- Répertoire du monde : clé `level-name` ou variable `VERDIGRIS_WORLD` (défaut `world`). Les chunks vivent dans `<monde>/chunks/<x>.<z>.bin`.
- Au premier besoin d'un chunk, le serveur le charge depuis son fichier s'il existe, sinon il le génère.
- Seuls les chunks effectivement modifiés sont écrits. L'écriture a lieu au plus tard toutes les 30 secondes, et systématiquement lors d'un arrêt propre (`Ctrl+C` ou `/stop`) avant la fin du processus. Chaque passage journalise le nombre de chunks écrits.
- Chaque écriture remplace le fichier cible de façon atomique (fichier temporaire puis renommage) et ne laisse aucun fichier temporaire après succès.
- Format maison : en-tête clair (magique `VRDG`, version de format, version de jeu) puis corps zlib de sections palettisées auto-descriptives. Un fichier illisible (mauvaise version, en-tête ou corps corrompu) est renommé en `<x>.<z>.bin.rejete` et le chunk est régénéré.

L'heure, la météo, les règles du jeu et le point d'apparition sont gardés dans les fichiers du jeu (`level.dat`, `data/minecraft/*.dat`). Hors périmètre : le format région vanilla `.mca` et les entités.

## Persistance des joueurs

Chaque joueur a un fichier `<monde>/players/data/<uuid>.dat` au format vanilla (NBT gzip) : position, regard, mode de jeu, vol, inventaire, armure, seconde main, case sélectionnée, vie, faim, air, feu, chute en cours, lieu de la dernière mort, expérience et livre de recettes. Un joueur déconnecté mort revient sur l'écran de mort. Un fichier écrit par un serveur vanilla 26.3 est lu tel quel, et inversement. Les champs que Verdigris ne gère pas encore (coffre de l'Ender, composants d'objets restés sur leur case) sont conservés.

- Écriture à la déconnexion quelle qu'en soit la cause, toutes les 30 secondes et à l'arrêt propre. La version précédente devient `<uuid>.dat_old`.
- Un fichier illisible est renommé en `<uuid>.dat.rejete` et `<uuid>.dat_old` prend le relais. Si le disque refuse l'accès, le joueur est refusé plutôt que d'écraser son fichier.
- L'UUID est celui du compte en mode en ligne, et dérivé du pseudo sinon : changer `online-mode` donne d'autres fichiers, comme en vanilla.

## Structure

| Chemin | Rôle |
|---|---|
| `crates/verdigris-protocol` | Codec et paquets, sans aucune entrée/sortie : VarInt, chaînes, trames compressées, login, configuration |
| `crates/verdigris-server` | Binaire `verdigris` : réseau tokio, une tâche par connexion, machine à états du protocole, sélection du générateur et `level.json` |
| `crates/verdigris-bots` | Binaire `verdigris-bots` : générateur de charge, un faux client 26.3 par bot |
| `crates/verdigris-worldgen` | Génération de relief pure (sans E/S ni tokio) : bruits, fonctions de densité, remplissage de chunk en catégories pierre/eau/lave/air |
| `crates/verdigris-protocol/data/26.3/network.json` | Registres synchronisés et tags de la 26.3 |
| `crates/verdigris-protocol/data/26.3/worldgen.json` | Réglages de bruit de l'overworld, fonctions de densité, bruits, règles de matériaux, climat des biomes et points climatiques des biomes (rapport `biome_parameters`, une ligne par point dans l'ordre température, humidité, continentalité, érosion, profondeur, bizarrerie, décalage) de la 26.3 |
| `tools/datagen.py` | Génère `network.json`, `gameplay.json` (types de dégâts et leurs étiquettes, composants food et consumable des aliments), `features.json` (placed features, features, fournisseurs d'état, features par biome et par étape), `spawns.json` (animaux et monstres de chaque biome avec poids et effectifs, chance de peupler un chunk neuf), `templates.json` (gabarits et listes de processeurs cités par ces features, tirés du `server.jar`), `blocks.json` (états de bloc, propriétés, objets, taille de pile maximale, durabilité et case d'équipement de chaque objet tirées du rapport des composants), `worldgen.json`, `crafting.json` (toutes les recettes triées par identifiant avec leurs champs, catégorie, groupe et display ids du livre, composants du résultat, durées de combustion au four et en haut fourneau ou fumoir, restes de fabrication, ensembles de propriétés, critères de déblocage des recettes), `static_registries.json`, `items.json` (composant outil de chaque objet), `combat.json` (attributs, arme, portée, blocage et équipement de chaque objet), `loot_tables.json` (tables de butin des blocs, des coffres et des créatures connues du serveur), `loot_items.json` (enchantements, enchantabilité et composants par défaut dont ces tables ont besoin) et `mining_enchantments.json` (effets des enchantements sur le minage) à partir du générateur de données officiel |
| `tools/PhysicsProbe.java` | Sonde qui interroge le `server.jar` officiel et exporte, pour chaque état de bloc dans l'ordre des identifiants, ses propriétés physiques absentes des rapports du générateur : air, liquide, solide historique, remplaçable, rendu solide, faces de support (pleine, centrale, rigide), faces de collision et d'occlusion par direction, fluide et niveau, lumière émise et atténuation, dureté, résistance aux explosions, friction, facteurs de vitesse et de saut, boîte de collision. `datagen.py` en tire `physics.json` |
| `tools/CollisionProbe.java` | Sonde qui exporte, pour chaque état de bloc, les boîtes de collision exactes, la friction, le facteur de vitesse et le fluide. Sa sortie est `collision.json` |
| `tools/CutsProbe.java` | Sonde qui exporte les coupes internes des formes de collision plus fines que leurs boîtes. Sa sortie est `shape_cuts.json` |
| `tools/oracle_items.py` | Lance un serveur officiel, y lâche des objets sur 51 surfaces et relève leur position à chaque tick |
| `tools/oracle_fluids.py` | Fait couler l'eau et la lave d'un serveur officiel dans 144 arènes tirées au hasard et relève chaque changement à 24 instants |
| `tools/oracle_currents.py` | Lâche des objets dans des courants, des colonnes de bulles, du feu, de la lave et des cactus d'un serveur officiel et relève position, vitesse, feu et santé à chaque tick |
| `tools/oracle_bodies.py` | Lâche de la TNT et du sable d'un serveur officiel sur 35 scènes et relève position, vitesse et contact au sol à chaque tick |
| `tools/oracle_chests.py` | Lance un serveur officiel, y pose des coffres de chaque table de butin avec une graine connue, les fait remplir et relève leurs cases dans `tests-data/oracle-coffres/coffres.json` |
| `tools/ComponentProbe.java` | Sonde qui fait juger par le `server.jar` officiel chaque ligne de `crates/verdigris-protocol/tests/data/components-26.3.txt` (type de composant, octets) et réécrit le verdict et la longueur lue |
| `tools/ComponentNbtProbe.java` | Sonde qui donne, pour chaque valeur acceptée d'un fichier de même format, sa forme NBT de sauvegarde et les octets relus par le `server.jar` officiel ; `crates/verdigris-protocol/tests/data/component-nbt-26.3.txt` en est un extrait |
| `tools/InteractProbe.java` | Sonde qui fait lire par le `server.jar` officiel chaque clic sur une entité de `crates/verdigris-protocol/tests/data/interact-26.3.txt` (octets du paquet en premier mot) et réécrit ce qu'il y trouve : entité, main, point visé, accroupi |
| `tools/RecipeProbe.java` | Sonde qui fait fabriquer par le `server.jar` officiel chaque grille 3 × 3 de `crates/verdigris-protocol/tests/data/special-crafting-26.3.txt` (neuf piles en octets réseau) et réécrit la recette trouvée, le résultat et les restes |
| `tools/MiningProbe.java` | Sonde qui interroge le `server.jar` officiel sur le minage et écrit `tests-data/oracle-minage` (mêmes bibliothèques que `PhysicsProbe`, un dossier de sortie en argument) |
| `tools/CarrierProbe.java` | Sonde qui pose puis casse dans le `server.jar` officiel chaque bloc qui garde les composants de son objet et écrit `tests-data/oracle-porteurs/porteurs.tsv` (mêmes bibliothèques que `PhysicsProbe`, un fichier de sortie en argument) |
| `tools/OrbProbe.java` | Sonde qui fait avancer des orbes d'expérience du `server.jar` officiel, tick par tick, dans les situations de `orb-physics-cases.json` et écrit `orb-physics.json` |
| `tools/PathProbe.java` | Sonde qui fait chercher un chemin à des créatures du `server.jar` officiel parties d'une barrière ou d'une porte, dans des terrains tirés au hasard, et écrit `creature-gates.json` ou, avec `loin` en quatrième argument, `creature-reaches.json` (fichier de sortie, nombre de cas et graine d'abord, `--add-opens java.base/java.lang=ALL-UNNAMED` à la machine Java, dans un dossier vide) |
| `tools/GestureProbe.java` | Sonde qui fait nourrir, bloquer et brouter des animaux du `server.jar` officiel par un joueur, puis les suit tick par tick, et écrit `creature-care.json` (fichier de sortie en argument, mêmes réglages que `PathProbe`) |
| `tools/BirthProbe.java` | Sonde qui fait naître 1 000 groupes de zombies dans le `server.jar` officiel, clique un œuf sur 80 zombies et essaie l'œuf en paisible, et écrit `zombie-risings.json` (fichier de sortie en argument, mêmes réglages que `PathProbe`). Avec `skeleton` en deuxième argument, fait naître 1 000 groupes de squelettes : `skeleton-risings.json`. Avec `spider`, 12 000 groupes d'araignées, dont elle garde ceux qui ont une cavalière : `spider-risings.json`. Avec `halloween` en troisième argument et `--add-opens java.base/java.time=ALL-UNNAMED`, déplace la fête au jour présent et fait naître 300 groupes |
| `tools/RideProbe.java` | Sonde qui fait vivre des couples montés dans le `server.jar` officiel, tick par tick, et relève la place de 216 cavaliers sur leur monture, et écrit `mount-rides.json` et `mount-seats.json` (les deux fichiers de sortie en arguments, mêmes réglages que `PathProbe`) |
| `tools/ShootProbe.java` | Sonde qui fait tirer à l'arc et à l'arbalète un joueur du `server.jar` officiel et écrit, selon le premier argument, les trames reçues par le tireur et un témoin (`trames`), `player-ammo.json` (`munitions`) ou `player-shots.json` (`tirs`, suivi des nombres de tirs à l'arc et à l'arbalète, 500 et 2 000) ; le fichier de sortie est le deuxième argument (mêmes bibliothèques que `PhysicsProbe`, `--add-opens java.base/java.lang=ALL-UNNAMED`) |
| `tools/SenseProbe.java` | Sonde qui relève sur le `server.jar` officiel ce qu'une créature perçoit et subit : avec `rayons 1500`, vues, points d'arrêt et exposition à une explosion dans un terrain tiré au hasard, sur des positions alignées aux blocs (fichier de sortie, relevé et réglages en arguments, `--add-opens java.base/java.lang=ALL-UNNAMED`, dans un dossier vide) : `sight-rays.json`. Avec `postures 4000`, boîte, œil, portée de mêlée et visée du squelette sur un joueur debout, accroupi, à la nage ou en vol plané : `player-postures.json`. Avec `gel`, vies de créatures dans la neige poudreuse, le feu, la lave et l'eau : `creature-frost.json`. Avec `charge 2000`, contacts et portée d'un joueur qui charge à la lance : `spear-charges.json` |
| `tools/SpawnProbe.java` | Sonde qui relève sur le `server.jar` officiel la difficulté locale, les chunks où le temps habité avance et les zombies apparus en 200 ticks sur 20 graines (nuit, crépuscule, jour, orage, lampes), et écrit `creature-nights.json` (fichier de sortie et dossier `worldgen/biome` généré en arguments, mêmes réglages que `PathProbe`). Avec une autre espèce en troisième argument, relève ses nuits et ses places autour de cases d'eau : `spider-nights.json`, `skeleton-nights.json`, `creeper-nights.json`. Un quatrième argument donne le nombre de graines, 120 pour ces trois espèces |
| `tools/creature_vectors.py` | Met en forme les relevés de créatures : vies, chemins, morts, gestes d'un joueur, tontes, chasses, alertes, renforts et ramassages d'un zombie, vies et naissances d'araignées et de creepers, vies, naissances et ramassages de squelettes (`creature-lives.json`, `creature-paths.json`, `creature-deaths.json`, `creature-gestures.json`, `creature-shearings.json`, `creature-hunts.json`, `zombie-alarms.json`, `zombie-calls.json`, `zombie-pickups.json`, `spider-hunts.json`, `spider-births.json`, `creeper-hunts.json`, `creeper-births.json`, `skeleton-hunts.json`, `skeleton-births.json`, `skeleton-pickups.json`) |
| `tools/footsteps.py` | Met en forme le bruit de pas de chaque bloc (`footsteps.json`) : dossier des relevés et dossier de sortie en arguments |
| `tools/volley_vectors.py` | Met en forme les relevés d'explosions, de vols de flèches et de tirs de squelette (`creature-blasts.json`, `arrow-flights.json`, `skeleton-shots.json`) : dossier des relevés et dossier de sortie en arguments |
| `tools/CreatureHitProbe.java` | Sonde qui démarre le serveur officiel, y fait frapper des animaux par un joueur et écrit `creature-hits.json` (fichier de sortie, nombre de coups, graine ; `--add-opens java.base/java.lang=ALL-UNNAMED` à la machine Java, dans un dossier vide). Le fichier versionné vient de `240 20261223` |
| `tools/oracle.py` | Construit le datapack de l'oracle et exporte ses chunks en fixtures de test |
| `crates/verdigris-protocol/data/26.3/flammability.json` | Chances d'allumage et de combustion des 254 blocs inflammables de la 26.3 |
| `crates/verdigris-protocol/data/26.3/footsteps.json` | Bruit de pas de chaque bloc de la 26.3 : son, volume et hauteur |
| `tests-data/item-physics.json` | Trajectoires d'objets au sol mesurées sur le serveur officiel |
| `tests-data/coups.json` | Combat vanilla : 125 coups joués par le serveur officiel (attaquant, victime, tirages, résultat) et délai de recharge de 44 objets ; les réels sont des chaînes, pour être relus au bit près |
| `tests-data/orb-physics.json` | Trajectoires d'orbes d'expérience : 100 situations, dont l'attraction par un joueur, l'eau, la lave et le feu |
| `tests-data/creature-lives.json` | Vies de 72 animaux relevées tick par tick sur le jeu : position, vitesse, corps, santé, feu, objectifs, chemin suivi et graines |
| `tests-data/creature-paths.json` | 150 recherches de chemin de huit créatures relevées sur le jeu, nœud par nœud avec type, malus et coûts |
| `tests-data/creature-deaths.json` | 2 100 morts de créatures relevées sur le jeu : arme ou tueur, feu, âge, laine, selle, objets, orbes et état des aléas |
| `tests-data/creature-hits.json` | 240 coups portés à des animaux par un joueur du serveur officiel, à main nue ou avec six armes et leurs enchantements : état avant et après de chaque animal et de l'attaquant |
| `tests-data/creature-blasts.json` | 14 explosions de créature relevées sur le jeu : terrain, santé des voisins, blocs retirés, objets et graine du niveau |
| `tests-data/arrow-flights.json` | 27 vols de flèches relevés tick par tick sur le jeu : position, vitesse, angles, tirages, sons et coups |
| `tests-data/skeleton-shots.json` | 40 tirs de squelette relevés sur le jeu : positions, difficulté, direction, vitesse et dégâts |
| `tests-data/player-ammo.json` | Munitions d'un joueur sur le jeu : 48 combinaisons d'arme, de mode, de flèche et d'enchantements, 80 rangements, sons et durée de charge par niveau de Charge rapide, 12 arbalètes chargées en NBT, taille permise d'une charge |
| `tests-data/player-shots.json` | 500 tirs d'arc et 2 000 d'arbalète d'un joueur sur le jeu : arme, regard, mouvement, graines et empreinte du résultat (position, vitesse, angles, usure, tons, aléa final) |
| `tests-data/creature-gates.json` | 80 recherches de chemin parties d'une barrière, d'un muret ou d'une porte, même format |
| `tests-data/creature-reaches.json` | 80 recherches de chemin vers des cibles lointaines, portée de naissance comprise, même format |
| `tests-data/creature-gestures.json` | 102 clics d'un joueur sur une créature relevés sur le jeu : objet tenu, âge et amour, réponse, main, sac et tirages |
| `tests-data/creature-shearings.json` | 200 tontes de huit séquences aléatoires `minecraft:shearing/sheep`, laine laissée et tirages |
| `tests-data/creature-care.json` | 65 vies d'animaux après un geste, 3 764 ticks : aléa, âge, `ForcedAge`, `AgeLocked`, persistance, position et particules |
| `tests-data/creature-births.json` | 96 groupes d'animaux qui apparaissent sur le jeu : tirages, variante, voix, laine, âge et portée |
| `tests-data/creature-hunts.json` | 17 vies de zombies sur le jeu, tick par tick : douze chasses, une porte, un œuf de tortue, une charge à la lance et deux noyades |
| `tests-data/zombie-alarms.json` | Dix zombies frappés sur le jeu et les voisins qu'ils préviennent |
| `tests-data/zombie-calls.json` | 30 appels de renforts du jeu : terrain, tirages, position et attributs du renfort |
| `tests-data/zombie-pickups.json` | Objets ramassés, échangés ou refusés par un zombie du jeu, avec son équipement avant et après |
| `tests-data/zombie-births.json` | 60 groupes de zombies qui apparaissent sur le jeu, tirage par tirage : difficulté, équipement, attributs |
| `tests-data/zombie-risings.json` | 1 000 autres groupes et 80 clics d'œuf : résultat et état final des deux aléas |
| `tests-data/spider-hunts.json` | 12 vies d'araignées sur le jeu, tick par tick : chasses, bonds, murs grimpés, fuites devant un tatou, feu, eau, étouffement |
| `tests-data/spider-births.json` | 60 groupes d'araignées qui apparaissent sur le jeu, tirage par tirage, dont quatre avec une cavalière et trois avec un effet |
| `tests-data/spider-risings.json` | 294 autres groupes d'araignées, tous avec une cavalière : équipement et enchantements du squelette, état final des deux aléas |
| `tests-data/spider-nights.json` | Araignées apparues de nuit sur le jeu : nombre, distances, et places prises autour de cases d'eau |
| `tests-data/creeper-hunts.json` | 12 vies de creepers sur le jeu, tick par tick, dont dix explosions avec leurs objets : chasses, fuites devant un chat ou un ocelot, chutes, feu, eau, lave |
| `tests-data/creeper-births.json` | 24 groupes de creepers qui apparaissent sur le jeu, tirage par tirage |
| `tests-data/skeleton-hunts.json` | 12 vies de squelettes sur le jeu, tick par tick : tirs à l'arc, mêlée, soleil, fuite devant un loup, et la fin de deux conversions dans la neige poudreuse |
| `tests-data/skeleton-births.json` | 60 groupes de squelettes qui apparaissent sur le jeu, tirage par tirage |
| `tests-data/skeleton-risings.json` | 1 000 autres groupes de squelettes : équipement, enchantements et état final des deux aléas |
| `tests-data/skeleton-pickups.json` | Trois ramassages d'un squelette du jeu, avec son équipement avant et après |
| `tests-data/sight-rays.json` | 1 500 regards, 1 500 rayons et 150 expositions relevés sur le jeu, la plupart au ras des arêtes |
| `tests-data/festive-births.json` | 300 groupes de zombies et 300 de squelettes nés sur le jeu un jour d'Halloween, citrouilles et aléa compris |
| `tests-data/creature-frost.json` | 34 vies de créatures dans la neige poudreuse, tick par tick : gel, lenteur, dégâts, chute amortie, neige fondue par une créature en feu |
| `tests-data/spear-charges.json` | Charges d'un joueur à la lance sur le jeu, tick par tick, et 2 000 visées parmi des blocs, la plupart au ras des arêtes |
| `tests-data/player-postures.json` | Ce qu'une créature voit et atteint d'un joueur selon sa posture, et la posture que le jeu choisit dans 19 situations |
| `tests-data/creeper-nights.json` | Creepers apparus de nuit sur le jeu : nombre, distances, et places prises autour de cases d'eau |
| `tests-data/skeleton-nights.json` | Squelettes apparus de nuit sur le jeu : nombre, distances, et places prises autour de cases d'eau |
| `tests-data/mount-rides.json` | 28 vies sur le jeu, tick par tick, presque toutes montées : petit zombie sur une poule en chasse, dans l'eau, en chute, tué ou privé de sa monture, zombie sur une araignée et sur un cochon, squelette sur une araignée à l'arc, à l'épée, au soleil ou changeant d'arme, et un squelette à pied sous des poutres |
| `tests-data/mount-seats.json` | Place et corps de 216 cavaliers sur leur monture, selon les deux espèces, l'âge et le lacet |
| `tests-data/creature-nights.json` | Difficulté locale, temps habité et répartition des zombies apparus de nuit, relevés sur le jeu |
| `tests-data/chunk-v7.bin` | Chunk écrit au format 7, pour la relecture des anciens mondes |
| `tests-data/creature-nurseries.json` | Animaux de 1 176 chunks neufs d'un monde vanilla, graine 20261029 |
| `tests-data/item-current.json` | Trajectoires et usure d'objets dans 57 courants et contacts, serveur officiel |
| `tests-data/falling-bodies.json` | Trajectoires de TNT et de blocs tombants dans 35 scènes chacune, serveur officiel |
| `tests-data/fluids.json` | Écoulements dans 144 arènes, serveur officiel, graine 26 |
| `tests-data/oracle-1a` | Relief vanilla de référence : 40 chunks, solide ou non solide bloc par bloc |
| `tests-data/oracle-1b` | Relief et aquifères vanilla : 64 chunks, air, solide, eau ou lave bloc par bloc |
| `tests-data/oracle-biomes` | Biomes vanilla : 64 chunks couvrant 21 biomes, un identifiant réseau par cellule de 4 × 4 × 4 blocs |
| `tests-data/oracle-materiaux` | Blocs vanilla après les règles de matériaux : 48 chunks au statut terrain, un identifiant de bloc u16 par case |
| `tests-data/oracle-carvers` | Blocs vanilla avec grottes et canyons : 48 chunks au statut terrain, même format que `oracle-materiaux` |
| `tests-data/oracle-features-fer`, `oracle-features-minerais` | Décoration vanilla : 84 chunks chacun, monde complet où seules quelques placed features sont actives (fer et argile ; 24 minerais et 3 disques) |
| `tests-data/oracle-coffres` | Butin vanilla : `coffres.json` donne, par table et par graine, les cases remplies par le jeu (1136 coffres, 58 tables) ; `generes.json` donne les coffres, générateurs et sables suspects de 29 chunks d'un monde vanilla |
| `tests-data/oracle-minage` | Minage vanilla : `outils.tsv` donne, par outil, l'empreinte FNV-1a de sa vitesse et de son droit au butin sur les 35 723 états ; `butin.tsv` donne, par bloc et par outil (0 main nue, 1 cisailles, 2 pioche en fer), les totaux de 500 tirages de sa table (objet, tirages qui le donnent, quantité) sur la graine 26 ; `butin-enchante.tsv` fait de même à la pioche en fer (0 Toucher de soie, 1 à 4 Fortune 1, 2, 3 et 7, 5 Toucher de soie et Fortune 3) ; `vitesse.tsv` donne l'empreinte de la part cassée par tick selon l'outil, Efficacité, Affinité aquatique, l'eau et l'appui |
| `tests-data/oracle-porteurs` | Blocs porteurs vanilla : `porteurs.tsv` donne, pour 95 blocs et jusqu'à 14 objets chacun, l'état posé, les butins à la main, au toucher de soie et en créatif, le contenu répandu et l'étiquette envoyée au client |

## Données du jeu

`network.json` contient les identifiants de registres et les tags du jeu. Il est produit par `tools/datagen.py` à partir de la sortie du générateur de données du `server.jar` officiel :

```sh
java -DbundlerMainClass=net.minecraft.data.Main -jar server.jar --server --reports --output generated
python tools/datagen.py generated server.jar crates/verdigris-protocol/data/26.3/network.json
```

`physics.json` demande en plus la sonde, compilée et lancée avec le jar versionné et ses bibliothèques (extraits par le bundler dans `versions/` et `libraries/`) :

```sh
javac -cp "versions/26.3/server-26.3.jar;libraries/..." -d probe tools/PhysicsProbe.java
java -cp "versions/26.3/server-26.3.jar;libraries/...;probe" PhysicsProbe sonde.json
python tools/datagen.py generated server.jar crates/verdigris-protocol/data/26.3/network.json sonde.json
```

`collision.json` et `shape_cuts.json` sortent directement de `CollisionProbe` et `CutsProbe`, compilées de la même façon.

La sonde des composants se compile et se lance de la même façon, avec le fichier de cas en entrée et en sortie :

```sh
java -cp "versions/26.3/server-26.3.jar;libraries/...;probe" ComponentProbe components-26.3.txt sortie.txt
```

Le `server.jar` n'est pas inclus dans ce dépôt. Le générateur de la 26.3 demande Java 25.

## Oracle du relief

Le relief généré par Verdigris est comparé à celui d'un serveur vanilla 26.3 sur la même graine (`20261029`). Pour isoler la forme du terrain, le monde de référence est créé avec un datapack qui retire les aquifères, les carvers et les features, et sans structures :

```sh
python tools/oracle.py datapack server.jar <monde>/datapacks/oracle-1a
```

Dans ce monde, un bloc est solide exactement quand la densité finale est positive. Les règles de matériaux remplacent la pierre par d'autres blocs solides sans changer cette frontière. Seule la glace posée au niveau de l'eau est ambiguë : elle est exclue de la comparaison.

Les chunks générés sont ensuite exportés en fixtures, un octet par bloc (0 non solide, 1 solide, 2 exclu), compressé en zlib, indexé par `(y + 64) * 256 + z * 16 + x` :

```sh
python tools/oracle.py export <monde>/dimensions/minecraft/overworld/region tests-data/oracle-1a 0,0 1,0
```

`tests-data/oracle-1a/index.json` décrit le format et liste les chunks.

La phase des aquifères a son propre oracle, `tests-data/oracle-1b` : même graine, datapack qui garde les aquifères (`--aquiferes`) et retire toujours carvers, features et structures, export à cinq valeurs par bloc (0 air, 1 solide, 2 exclu, 3 eau, 4 lave, option `--fluides`). Il compte 64 chunks : les 40 de `oracle-1a` et 24 choisis pour leur eau souterraine et leur lave d'aquifère. Les fluides courants (niveau différent de 0) sont exclus : ils viennent de l'écoulement pendant que le monde vanilla tournait, pas de la génération.

```sh
python tools/oracle.py datapack server.jar <monde>/datapacks/oracle-1b --aquiferes
python tools/oracle.py export <monde>/dimensions/minecraft/overworld/region tests-data/oracle-1b 0,0 1,0 --fluides
```

Les biomes ont leur oracle, `tests-data/oracle-biomes`, tiré du même monde : un octet par cellule de 4 × 4 × 4 blocs, l'identifiant réseau du biome (ordre du registre `minecraft:worldgen/biome` de `network.json`), indexé par `(qy + 16) * 16 + qz * 4 + qx`. Les 64 chunks sont choisis pour couvrir les 21 biomes présents autour du point d'apparition.

```sh
python tools/oracle.py export-biomes <monde>/dimensions/minecraft/overworld/region tests-data/oracle-biomes 0,0 1,0
```

Les règles de matériaux (surface, filons, deepslate) ont l'oracle `tests-data/oracle-materiaux`, tiré du même monde mais seulement des chunks au statut `terrain` à `spawn` : les chunks complets ont été modifiés par le jeu en marche (gel de l'eau autour du point d'apparition). Chaque case vaut l'identifiant du bloc (champ `id` de `blocks.json`) en u16 petit-boutiste, indexé comme `oracle-1a`. Les 48 chunks couvrent 21 types de blocs ; aucun biome à sable ni badlands n'est généré autour du point d'apparition de la graine.

```sh
python tools/oracle.py export-blocs <monde>/dimensions/minecraft/overworld/region tests-data/oracle-materiaux 0,0 1,0
```

Les carvers (grottes et canyons) ont l'oracle `tests-data/oracle-carvers` : monde vanilla avec aquifères et carvers actifs, features vidées et sans structures (`--carvers`), mêmes règles d'export que `oracle-materiaux`. Les 48 chunks sont choisis pour leur air souterrain et leur lave de fond.

```sh
python tools/oracle.py datapack server.jar <monde>/datapacks/oracle-carvers --carvers
python tools/oracle.py export-blocs <monde>/dimensions/minecraft/overworld/region tests-data/oracle-carvers 0,0 1,0
```

La décoration a deux oracles tirés de mondes vanilla complets (aquifères, carvers et matériaux actifs, sans structures) où un datapack met `count` à 0 dans toutes les placed features sauf celles listées dans `enabled_placed_features` de chaque `index.json`. Les listes des biomes ne changent pas, donc les index globaux des features non plus. Seuls les chunks au statut `initialize_light` sont gardés : décorés, jamais simulés. Sur `oracle-features-minerais`, les filons qui débordent d'un chunk sur l'autre dépendent de l'ordre de décoration des chunks, propre à chaque exécution de vanilla : environ 0,7 % des blocs décorés ne sont pas reproductibles à l'identique.

La porte oracle 1a est le test d'intégration `final_fill_matches_oracle_on_all_chunks` du crate `verdigris-worldgen`. Elle construit le générateur en mode `AquiferMode::Disabled` (règle simple, sans aquifères), remplit les 40 chunks et exige l'égalité exacte (solide ⇔ pierre) sur toutes les cases non exclues, avec diagnostic de chunk, position et densité en cas d'écart :

```sh
cargo test -p verdigris-worldgen --test oracle
```

La porte oracle 1b est le test `aquifer_categories_match_oracle_1b`. Elle lit `tests-data/oracle-1b/index.json` (format 2, graine 20261029, `min_y` −64, hauteur 384, 64 chunks), construit le générateur en mode `AquiferMode::Noise` (aquifères de la spec 05) et exige l'égalité exacte des quatre catégories (solide, eau, lave, air) sur toutes les cases non exclues, avec par chunk le nombre de cases fausses par couple (attendu, obtenu) et les premières positions :

```sh
cargo test -p verdigris-worldgen --test oracle_1b
```

Le mode d'aquifère est explicite à la construction : `WorldGenerator::new(seed)` crée le générateur en `Noise` (défaut du serveur `VERDIGRIS_GENERATOR=noise`), `WorldGenerator::with_mode(seed, AquiferMode::Disabled)` garde la règle simple de la porte 1a. La présence du champ `aquifers` dans `worldgen.json` ne pilote jamais le mode.

## Mesure de charge

Le binaire `verdigris-bots` ouvre un grand nombre de faux clients Java 26.3 (protocole 777) pour mesurer la tenue en charge d'un serveur. Chaque bot se connecte en **mode hors ligne** (UUID dérivé du pseudo, compression zlib), donc à un serveur en `online-mode=false`, Verdigris compris ; il traverse login puis configuration, entre en jeu, répond aux keep-alive, ping et téléportations, accuse réception des lots de chunks et émet un tick toutes les 50 ms. Les données de chunks reçues sont comptées puis **jetées** : rien n'est conservé en mémoire.

Le générateur ne dépend d'aucune particularité de Verdigris : il n'utilise que les identifiants et formats de la 26.3, et fonctionne donc aussi contre un serveur **vanilla** ou **Paper** 26.3 configuré en mode hors ligne (`online-mode=false`). Le mode hors ligne des deux côtés est la condition d'une comparaison équitable.

```sh
cargo run --release -p verdigris-bots -- \
  --count 200 --rate 10 --duration 60 --walk 4 --view-distance 8 --json report.json
```

Le même appel vise un serveur vanilla ou Paper hors ligne en précisant `--host` et `--port` :

```sh
cargo run --release -p verdigris-bots -- \
  --host 127.0.0.1 --port 25565 --count 200 --rate 10 --duration 60 --json report.json
```

Options :

- `--host` (défaut `127.0.0.1`), `--port` (défaut `25565`) ;
- `--count N` : nombre de bots (erreur si `0`) ;
- `--rate R` : bots lancés par seconde (erreur si non fini ou `<= 0`), intervalle de lancement `1/R` ;
- `--duration S` : durée de mesure en secondes (défaut `60`), **décomptée à partir du dernier lancement** ;
- `--prefix` (défaut `Bot`) : les pseudos sont `Bot0001`, `Bot0002`, … (quatre chiffres, index à partir de 1) ;
- `--view-distance` (défaut `8`), `--walk D` : déplacement aléatoire de `D * 0,05` bloc par tick dans le plan XZ (défaut `0`, erreur si négatif ou non fini) ;
- `--json <chemin>` : écrit le rapport final en JSON (écriture atomique).

La fenêtre de mesure démarre après la montée en charge : `measure_deadline = fin de la montée + duration`. À cette échéance l'arrêt global est déclenché ; `Ctrl+C` le déclenche aussi immédiatement, et tous les bots se terminent proprement. Un bot encore en jeu à l'arrêt est compté « en jeu » (ce n'est pas un échec).

Délais par défaut (en dur) qui produisent la cause d'échec `Timeout` : connexion TCP 10 s, login 15 s, configuration 15 s, première position en jeu 20 s, silence réseau en jeu 30 s.

Contre Verdigris, le serveur visé doit accepter les bots : `white-list=false` et `max-players` au moins égal au nombre de bots.

Toutes les 5 secondes, un rapport intermédiaire affiche les bots en jeu, les échecs, les chunks par seconde et le débit. Le rapport final (texte et JSON) donne les bots demandés, en jeu et en échec ventilés par cause, les raisons de déconnexion lisibles, les percentiles p50/p95/p99 et le maximum (avec leur taille d'échantillon `n`) des durées jusqu'au login terminé, à l'entrée en jeu et au premier chunk, ainsi que les chunks et octets reçus.

Hors périmètre : le mode online (chiffrement, authentification), le chat, l'édition du monde, le rendu, et la mesure de la charge CPU ou mémoire côté serveur.

Un test de conformité rejoue une séquence login → configuration → jeu au format 26.3 sans socket réel et vérifie les réponses de la machine à états, indépendamment de Verdigris. Un test d'intégration optionnel, activé par `VERDIGRIS_BOTS_EXTERNAL_PORT`, lance 20 bots contre un serveur vanilla ou Paper hors ligne déjà démarré sur ce port :

```sh
VERDIGRIS_BOTS_EXTERNAL_PORT=25565 cargo test -p verdigris-bots -- --ignored external_offline
```

## Vérifications

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

La CI GitHub Actions exécute ces trois commandes à chaque push et pull request.

## Licence

Au choix, [MIT](LICENSE-MIT) ou [Apache 2.0](LICENSE-APACHE).

Verdigris n'est ni affilié à Mojang ni approuvé par Mojang ou Microsoft. Minecraft est une marque de Mojang Synergies AB.
