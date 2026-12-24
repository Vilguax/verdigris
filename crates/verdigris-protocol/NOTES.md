# Notes du protocole Verdigris

## Codecs d'inventaire

- Les paquets 0x12 (Container Click) et 0x13 (Container Close) sont décodés par
  `decode_play` vers les variantes `Serverbound::ContainerClick` et
  `Serverbound::ContainerClose`, hors du repli `PlayIgnored`. Un corps malformé
  propage l'erreur de `decode_container_click`/`decode_container_close`
  (`PrefixedArrayTooLong`, `PrefixedArrayLengthNegative`, octets en trop) au lieu
  de retomber sur `PlayIgnored`.
- Bornes de sécurité avant toute lecture d'entrée : `MAX_CHANGED_SLOTS = 128`
  pour la liste de cases modifiées d'un clic, `MAX_HASHED_COMPONENTS = 256` pour
  chacune des listes de composants ajoutés/retirés d'une `HashedStack`. Une
  longueur négative donne `PrefixedArrayLengthNegative`, une longueur au-delà de
  la borne donne `PrefixedArrayTooLong`, et ces deux erreurs tombent AVANT la
  lecture des entrées (donc jamais confondues avec un `UnexpectedEof`).
- Le `mode` d'un clic est lu en `VarInt` puis converti par `ClickType::from_raw`.
  Toute valeur hors de 0..=6 (y compris négative) retombe sur `Pickup` (stratégie
  ZERO), au lieu de rejeter le paquet. L'ordre et les doublons de la liste de
  cases modifiées sont préservés tels quels.

## Point INCERTAIN de `HashedStack::matches`

- Une `ItemStack::Item` dont le `count` est <= 0 est traitée comme une pile vide
  (équivalente à `ItemStack::Empty`). Une `HashedStack::Item` comparée à une pile
  vide renvoie donc `false`, et une `HashedStack::Empty` comparée à une telle pile
  renvoie `true`. INCERTAIN : la comparaison exacte d'un objet renseigné face à
  une case vide n'a pas de vecteur de capture de référence ; la règle retenue
  (objet vs vide => false, composants non vides => false) suit le modèle vanilla
  mais devra être recroisée si un oracle devient disponible.

## Composants d'objets

- `ItemStack::Item` porte un `ItemComponents` : la différence avec les composants par défaut de
  l'objet, valeurs ajoutées et types retirés, triés par identifiant de type. Une pile sans différence
  ne coûte qu'un pointeur nul, une pile avec différence partage un `Arc`. `ItemStack::new` construit une
  pile nue, `ItemStack::with_components` une pile complète.
- Une valeur reste la suite d'octets reçue, conservée telle quelle : les 122 types de la 26.3 passent
  donc sur le réseau et sur le disque sans être interprétés. Seuls `damage`, `max_damage`,
  `max_stack_size` et `unbreakable` ont un accès typé.
- Le paquet créatif préfixe chaque valeur de sa longueur (`read_delimited`), les paquets sortants non
  (`write`). Une valeur mal formée décalerait la lecture chez tous les autres joueurs :
  `component_shape.rs` décrit donc la forme exacte des 122 types et refuse tout écart à l'entrée.
  L'erreur remonte en `ProtocolError` et ferme la connexion fautive. Aucune allocation ne dépend d'une
  longueur annoncée, l'imbrication est limitée à 512 niveaux et le NBT au quota vanilla de 2 Mio.
- `component_nbt.rs` traduit une valeur réseau vers sa forme de sauvegarde et retour, par une table
  de 107 types sur 122. Une liste de textes simples et composés prend la forme de vanilla, chaque élément
  simple enveloppé sous une clé vide. Une valeur en ligne là où vanilla pointe un registre (motif
  d'armure, instrument), un champ inconnu ou plus de 64 niveaux rendent `None` : l'appelant garde alors
  l'original.
  Un identifiant reçu sans espace de noms reste court, là où vanilla écrit `minecraft:` devant.
  `tests/data/component-nbt-26.3.txt` (`type réseau nbt`) vient de `tools/ComponentNbtProbe.java`.
- `component_text.rs` et `component_content.rs` vérifient le contenu NBT : textes (contenu, style, clic,
  survol), verrous, prédicats partiels, recettes, butin, décorations de carte, bâton de débogage. Un
  contenu que le client officiel refuse de décoder coupe la connexion de tous ceux qui voient l'objet.
  L'erreur est `InvalidComponentContent`. Une clé écrite deux fois dans deux encodages est refusée :
  vanilla garde la dernière, nous ne saurions pas laquelle.
- Un objet montré au survol est vérifié comme un vrai objet : ses composants doivent être dans la forme
  que vanilla écrit, tenir en 64 Kio, et l'emboîtement de survols s'arrête à 8. La profondeur est une
  seule somme sur les formes, les textes et les objets montrés (512).
- Lu sur le disque (`read_stored`), un composant au contenu refusé est écarté seul : le chunk, l'objet et
  ses autres composants restent. Une valeur mal formée reste une corruption.
- `tests/data/components-26.3.txt` : 7513 cas jugés par le `server.jar` à travers
  `tools/ComponentProbe.java`, un par ligne (`type verdict longueur hexa`). `y` accepté, `n` refusé, `s`
  forme NBT valide mais contenu refusé par vanilla, `r` accepté par vanilla et refusé ici. Le verdict
  et la longueur lue doivent être identiques des deux côtés.
- Refusés ici, acceptés par vanilla (cas `r`) : texte qui n'est pas de l'UTF-8 valide, sélecteur à
  crochets, chemin NBT à filtre ou entre guillemets, dialogue écrit sur place, nombre à virgule ou hors
  bornes là où vanilla attend un entier, prédicat de composant non vide hors dégâts, enchantements,
  données libres et type de villageois, objet montré avec un des 15 types sans forme de
  sauvegarde ici (`can_break`, `can_place_on`).
- Une identité répétée dans une table d'enchantements est refusée si une seule de ses valeurs est hors
  bornes, là où vanilla ne garde que la dernière.
- L'égalité compare les octets : deux tables d'enchantements dans un ordre différent sont différentes.
- Plus de 16 couches de bannière et la génération 3 d'un livre sont acceptées, comme par vanilla.

## Équipement (`equip_slot`)

- `equip_slot(item_id)` lit `item_props.<nom>.equip_slot` dans `blocks.json`
  (26.3). Les valeurs `head`, `chest`, `legs`, `feet`, `offhand` donnent la
  catégorie `EquipSlot` correspondante ; `null`, `body` et `saddle` donnent
  `None` (non portable sur un emplacement d'armure/main secondaire du joueur).
  Toute autre chaîne provoque une panique au chargement nommant l'objet, pour
  détecter une donnée inattendue au lieu de l'ignorer.
- Histogramme attendu sur les 1658 objets de 26.3 : Head 16, Chest 8, Legs 7,
  Feet 7, Offhand 1, None 1619. Un id négatif ou hors table renvoie `None`.

## Registres statiques (`static_registries.json`)

- `minecraft:data_component_type` (122), `minecraft:data_component_predicate_type` (15),
  `minecraft:map_decoration_type` (40), `minecraft:attribute` (40), `minecraft:mob_effect` (40),
  `minecraft:potion` (46) et `minecraft:villager_type` (7) bornent les identifiants lus dans les composants.
- Ces registres et `minecraft:menu` (25), `minecraft:block_entity_type` (49),
  `minecraft:entity_type` (161) et `minecraft:sound_event` (1991) sont extraits du
  rapport `registries.json` par `tools/datagen.py` (`server_jar_sha1`
  `33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c`). La clé `default` du registre
  `entity_type` est ignorée : seul l'id de protocole de chaque entrée est retenu.
- Au chargement, chaque registre est transformé en table indexée par id. Si les
  ids ne forment pas exactement `0..n-1` (trou, doublon, ou id hors borne), le
  chargement panique en nommant le registre fautif. Les recherches par nom ou par
  id renvoient `None` pour une entrée, un id ou un registre inconnu, sans jamais
  paniquer à l'appel.

## Outils et butin (`items.json`, `loot_tables.json`)

- `items.json` porte, par objet, `max_damage`, `damage`, `equip_slot` et le
  composant `tool`, seul lu ici (la durabilité vient de `blocks.json`). Le rapport vanilla omet les valeurs par défaut du composant
  `tool` ; `datagen.py` les écrit (`default_mining_speed` 1,
  `damage_per_block` 1, `can_destroy_blocks_in_creative` vrai).
- `item_tables.rs` résout les blocs des règles d'outil (tags compris) au
  chargement. Un tag, un bloc ou un objet inconnu provoque une panique nommée.
- `loot_tables.json` garde le JSON vanilla tel quel : 1201 tables de blocs, 58 de
  coffres, les prédicats nommés que ces tables citent, et l'inventaire des types
  rencontrés, séparé entre blocs et coffres.
- Le format 26.3 diffère de la 1.21 : `condition` (un seul objet ou le nom d'un
  prédicat) remplace `conditions`, `modifier` remplace `functions`, et
  `match_block` remplace `block_state_property`.
- Un bloc mural (`wall_torch`, `oak_wall_sign`) n'a pas de table à son nom : il
  utilise celle du bloc posé au sol. La règle « retirer `wall_` du nom » a été
  comparée à `Block.getLootTable` du jar sur les 1286 blocs, sans écart.
- `block_destruction` porte l'identifiant 5 dans `packets.json`.

## Expérience des blocs (`block_experience.json`)

- Absente des rapports et des data packs vanilla. Relevée sur le jar 26.3 : 3000 casses de chaque
  bloc avec une pioche en netherite (60 quand aucune n'a rien donné), en comptant les points des orbes
  créées. Tout bloc hors de la table n'en donne aucun, `trial_spawner` compris.
- Les sept blocs infestés n'ont pas pu être mesurés : leur casse fait naître une créature, ce que la
  sonde ne sait pas simuler. Ils sont supposés sans expérience.
- Chaque bloc porte une liste de tirages uniformes, bornes comprises, à additionner. Seul `spawner` en a
  plusieurs : 15, puis deux tirages de 0 à 14.
- `unenchanted` liste les blocs dont l'expérience ignore les enchantements. Mesuré sur le jar avec Toucher
  de soie : tous tombent à 0, sauf `spawner`. Fortune ne change rien.

## Enchantements de minage (`mining_enchantments.json`)

- Extrait par `datagen.py` des enchantements officiels : ceux qui touchent un attribut de minage ou
  l'expérience des blocs. Une forme de valeur, une case ou un champ inconnu arrête l'extraction ou le
  chargement.
- `mining_attributes_payload` écrit `update_attributes` (0x86) pour ces seuls attributs.

## Enchantements et butin des coffres (`loot_items.json`, `enchantment_tables.rs`)

- `loot_items.json` porte ce que les tables de coffres demandent en plus : poids, niveau maximal, coûts,
  objets admis et exclusions des 43 enchantements, enchantabilité de 77 objets, et la valeur par défaut des
  deux composants qu'une table peut réécrire à l'identique (corne de chèvre, fiole de mauvais augure).
- `level_for(puissance)` rend le plus haut niveau dont l'intervalle de coût contient la puissance ;
  `are_compatible` lit les ensembles d'exclusion dans les deux sens.

## Recettes (`crafting.json`, `recipes.rs`)

- `recipe_book()` rend la base chargée une seule fois. Le serveur l'appelle au démarrage : une donnée
  incohérente (tag, objet ou effet inconnu, ingrédient vide, motif faux, numéros d'affichage ou groupes
  non contigus, génération de livre hors de 0 à 2, forme de feu d'artifice inconnue) l'empêche de
  partir. Le message donne la valeur fautive, et la recette quand sa forme est lisible.
- Chaque `Ingredient` porte ses objets déjà résolus et, s'il vient d'un tag, le nom du tag : la
  correspondance se sert des objets, le réseau du nom.
- `RecipeResult` porte ses composants. Seules les 17 soupes suspectes en ont. `datagen.py` refuse tout
  autre composant de résultat, pour qu'une nouvelle version ne le perde pas en silence.
- `Unlock.items` liste des critères, un objet ou un tag chacun, et un seul suffit : du silex ou une plume
  débloquent la flèche. Le serveur les évalue dans `recipe_book.rs`.

## Moteur de fabrication (`crafting.rs`)

- Logique pure : `CraftingInput::new(côté, grille)` réduit la grille à la boîte de ses cases pleines,
  `craft` rend la recette et la pile, `craft_remainders` les restes case par case.
- Une famille de recettes répond à trois questions dans `RecipeKind` : `takes` (combien de cases
  pleines), `assemble` (le résultat, ou `None` si la grille ne correspond pas) et `remainders`. La
  recherche suit l'ordre alphabétique des identifiants, toutes familles confondues : quatre briques en
  croix donnent donc `decorated_pot`, jamais `decorated_pot_simple`, et de même pour `firework_rocket`.
- Les recettes spéciales sont vérifiées contre `tests/data/special-crafting-26.3.txt` : des grilles tirées
  au hasard, fabriquées par le `server.jar` à travers `tools/RecipeProbe.java` (recette, résultat, restes).
- Teintures (`dye_crafting.rs`) : la couleur vient du composant `dye` de la pile, l'objet doit en plus être
  dans le tag `dyes`. Une forme d'explosion inconnue devient la petite boule.
- Motifs et réparation (`cross_crafting.rs`) : un résultat dont le composant égale celui du prototype ne le
  porte pas (quatre briques nues, usure nulle). La réparation ignore `unbreakable` et ne garde que les
  malédictions. `map_extending` est écrite et testée, mais ne correspond jamais : le serveur n'a pas de
  données de carte à lui donner (dernier argument de `extend_map`).
- Copies (`copy_crafting.rs`) : la bannière à motifs et le livre écrit restent dans leur case.
- Un résultat qui dépasse sa taille de pile, qui est à la fois empilable et usable, ou dont le contenu
  déborde devient une pile vide, comme en vanilla. Exceptions relevées sur le jar : la réparation n'est pas
  contrôlée, et une transmutation d'un seul objet ne correspond alors pas du tout.
- Un ingrédient ne regarde que l'objet, jamais la quantité ni les composants.
- Si aucune recette ne correspond plus au calcul des restes, chaque case rend une copie de son contenu,
  comme vanilla. L'appelant ne doit donc demander les restes que d'une grille qui donne un résultat.

## Paquets du livre de recettes (`recipe_display.rs`)

- `write_entry` écrit un affichage à partir de la recette seule : les 1746 entrées et `update_recipes`
  sont comparés octet pour octet à une capture d'un serveur officiel (`tests/data/recipe-displays-26.3.bin`,
  `update-recipes-26.3.bin`). Une recette sans `displays` n'apparaît jamais dans le livre.
- Un ingrédient venu d'un tag part avec le nom du tag, les autres avec leurs identifiants d'objets.
- L'indice d'une recette dans `recipe_book()` suit l'ordre alphabétique, donc aussi celui des affichages.
  `map_cloning` en a huit, `index_of_display` les ramène tous à la même recette.
- `RecipeKind::requirements` donne les ingrédients de placement, dans l'ordre des cases.

## Fourneaux (`furnace.rs`)

- Logique pure : `Furnace::tick` fait avancer d'un tick les trois cases et l'état de cuisson. La règle vient
  de 1267 fourneaux posés sur un serveur officiel, tick par tick (`tests-data/furnace.json`, relevé par
  `tools/oracle_furnaces.py`), et le test les rejoue tous.
- La reprise d'une cuisson dans un four plus rapide se calcule en `f32` : en `f64`, une vingtaine de cas
  sont décalés d'un tick.
- Un objet qui ne brûle pas dans la case combustible remet la vitesse à 1 et la cuisson à zéro.
- Remplacer ou vider l'entrée (`BlockEntity::set_slot`) remet la progression à zéro et la durée totale à
  celle de la recette, ou à 200 sans recette. L'état d'un fourneau neuf est entièrement nul.
- `World::tick_furnaces` ne parcourt que les chunks qui ont porté un fourneau. Un fourneau cassé laisse
  ses cuissons non récompensées dans `World::take_spilled_cooking`.
- Limite : une pile de seaux de lave (impossible sans composant `max_stack_size`) perd le seau vide de
  chaque unité brûlée, sauf la dernière.

## Fichier de chunk (block entities, D6/D9/D10)

- Le format disque est en version 8 : la version 7, plus le temps habité du chunk en `i64` gros-boutiste
  à la fin du corps, avant le flux des créatures. Un nombre négatif est lu comme 0. Une version 7 se lit
  sans perte, avec un temps habité nul : `tests-data/chunk-v7.bin` est un fichier écrit par cette version.
- Version 7 : le corps compressé de la version 6, inchangé, puis un second flux
  zlib pour les créatures. `VarInt` du nombre, puis par créature sa longueur en `VarInt` et son composé
  NBT. `read_chunk` rend les blocs même si ce second flux est abîmé ou coupé (`lost_creatures`) : une
  créature ne coûte jamais un bloc.
- Version 6 : la version 5, plus une liste finale des composants portés par les
  blocs posés. `VarInt` du nombre, puis par entrée l'octet de position, le `y` en `i16` et les composants au
  format du paquet créatif. Bloc sans entité, doublon, liste vide, type retiré, ou composant que le bloc
  range ailleurs (`container` et `container_loot` d'un conteneur, `block_state`, `block_entity_data`)
  donnent `Corrupt`.
- Version 5 : la version 4, plus une liste finale des contenus générés et pas encore distribués. `VarInt` du nombre, puis par entrée l'octet de position, le `y` en `i16` et une
  marque : 1 pour un butin (table en longueur et octets, graine `i64`), 2 pour la créature d'un
  générateur (`VarInt` du registre `entity_type`). La block entity doit figurer dans la liste
  précédente ; marque inconnue, doublon, table vide ou de plus de 255 octets, créature inconnue ou
  butin sur un four donnent `Corrupt`.
- Version 4 : la version 3 plus deux listes de ticks planifiés à la fin du corps,
  blocs puis fluides : `VarInt` du nombre, puis par tick l'octet `x << 4 | z`, le `y` en `i16`, le bloc
  ou le fluide en `VarInt`, le délai restant en `VarInt`, la priorité sur un octet. L'ordre de la liste
  est l'ordre de planification et départage deux ticks de même date.
- Version 3 : la version 2 décrite ci-dessous, plus la différence de composants
  de chaque pile après sa quantité, au format du paquet créatif (longueurs comprises). Une pile nue
  ajoute deux octets nuls. Des composants mal formés donnent `Corrupt`. Le corps décompressé est limité
  à 256 Mio, parce que des piles créatives peuvent peser plusieurs mégaoctets chacune.
- Un four, un haut fourneau ou un fumoir ajoute après ses cases, en `VarInt` : combustion restante, durée
  du combustible, progression, durée de cuisson, vitesse (1 ou 2), nombre de recettes utilisées, puis pour
  chacune son identifiant (longueur et octets) et son compteur. Une valeur hors de `0..=32767`, une recette
  inconnue, d'un autre type de fourneau ou en double donne `Corrupt`.
- Version 2. Après les 24 sections, le corps porte la
  liste des block entities de conteneur : `VarInt` du nombre, puis par entrée un
  octet `(x & 15) << 4 | (z & 15)`, le `y` absolu en `i16` gros-boutiste, le type
  en `VarInt`, un `VarInt` du nombre de cases non vides, puis chaque case non vide
  en ordre croissant sous la forme case `u8`, objet `VarInt`, quantité `VarInt`.
  Les cases vides sont omises. L'ordre des entrées suit la clé locale x, z, puis y.
- `decode_chunk` lit toujours les versions 1 à 8, sans ticks avant la 4. Une version 1 rend une colonne
  sans aucune block entity, même si un état conteneur est présent : c'est le monde
  qui recrée la block entity en mémoire au chargement (D6). Toute autre version
  rend `WrongFormatVersion { found }`.
- Validation stricte d'un corps v2 : nombre négatif, type hors du registre des
  conteneurs, `y` hors `-64..=319`, état de la cellule incompatible avec le type
  annoncé (couvre aussi une cellule d'air), position en double, nombre de cases
  hors `0..=27`, case hors borne ou en double, quantité hors `1..=99`, objet nul
  ou de taille de pile nulle, ou octets restants après la liste donnent tous
  `Corrupt` ; un corps coupé donne `Truncated` ou `Corrupt`. Un état conteneur
  sans entrée n'est pas une erreur, la réparation au chargement s'en charge.
- Pas de migration sur disque : un fichier v1 propre est lu tel quel et n'est
  jamais réécrit par la seule lecture. Il ne passe en v8 que lorsqu'une écriture
  d'état, de contenu ou de tick resalit le chunk, puis via `flush_dirty`.

## Apparitions par biome (`spawns.json`, `spawns.rs`)

- `biome_spawns(biome)` donne la chance de peupler un chunk neuf et les groupes des catégories `creature` et
  `monster` : espèce, poids, effectif. Un effectif fixe a deux bornes égales, et ne coûte aucun tirage.
- `datagen.py` s'arrête si un biome utilise une forme d'effectif qu'il ne connaît pas.

## Blocs porteurs (`carriers.rs`)

- Bannière, tête, ruche, boîte de Shulker, conteneur, pot décoré, balise, statue de golem : `FAMILIES` donne
  pour chacun le type d'entité, le nombre de cases et s'il accepte une table de butin.
- `World::place_dressed` pose un bloc avec les composants de l'objet, sous le même verrou que le journal.
  `container` remplit les cases (le surplus se perd), `container_loot` devient le butin en attente, le reste
  va dans `BlockEntity::carried`. Les composants retirés de l'objet, `block_state` et `block_entity_data` ne
  sont pas gardés. `state_from_item` applique `block_state` à l'état avant la pose.
- `BlockEntity::components` rend l'ensemble, cases comprises. Une boîte de Shulker garde ses piles dans
  l'objet, tout autre conteneur les répand (`keeps_contents`). `World::pack` lit l'entité avant la casse et
  vide la boîte sous le même verrou : deux casses au même instant ne doublent pas le contenu.
- `carrier_tag` donne ce que le client doit savoir : motifs et nom d'une bannière, profil d'une tête,
  tessons d'un pot. Une étiquette de plus de 64 Kio n'est pas envoyée : un objet créatif géant rendrait le
  chunk trop gros pour partir.
- Écart : le `block_entity_data` d'un objet est ignoré à la pose, là où vanilla l'applique au bloc.

## Butin en attente et générateurs (`blockentity.rs`, `world.rs`)

- `BlockEntity::loot` garde la table et la graine d'un conteneur ou d'un sable suspect, `creature` celle
  d'un générateur. Aucun des deux ne part au client pour un conteneur : vanilla envoie un NBT vide.
- Le premier accès au contenu (`open_container`, `with_container`, `set_block_entity_slot`, retrait par
  `set_state`) remplit les cases par le `LootSource` donné à `World::with_loot` et efface la table, le tout
  sous le verrou de la colonne : ouvrir et casser en même temps ne double ni ne perd rien.
  `World::block_entity` lit sans déclencher.
- Un sable suspect garde sa table même cassé sans brosse : il ne passe jamais par `LootSource`.
- Le biome donné au tirage est celui du quart de bloc, sans le flou de vanilla. Seule la table
  `abandoned_mineshaft` lit le biome, l'écart ne se voit donc qu'à une frontière de biomes.
- `update_tag` écrit le NBT du générateur dans le paquet de chunk avec les valeurs par défaut de vanilla ;
  `Delay` vaut toujours 20, faute de cycle d'apparition.

## Titre de l'écran (`open_screen_payload`)

- `open_named_screen_payload` prend un titre déjà encodé : le nom d'un conteneur renommé.
- Le titre est encodé via `text::write_nbt`, sans réimplémentation du NBT. Un
  titre `Component::translate("container.chest")` produit le NBT anonyme
  `0a 08 0009 "translate" 000f "container.chest" 00`, conforme au vecteur de
  référence. Les cinq encodeurs n'écrivent jamais l'identifiant de paquet : ils
  rendent uniquement la charge utile, comme `container_set_slot_payload`.

## Survie (`survival.rs`, `damage.rs`, `food.rs`)

- `login` et `respawn` écrivent le même bloc, `SpawnInfo`. Le mode de jeu
  précédent y vaut 0 quand il est absent et n + 1 pour le mode n ; l'ancien -1
  était lu par le client comme « mode -2 ».
- Dans `damage_event` et `sound`, les ids d'entité et de son sont décalés de 1
  par les encodeurs : l'appelant passe l'id du registre, 0 est réservé à
  « aucun ». Les coordonnées d'un son sont multipliées par 8 puis tronquées vers
  zéro.
- `damage.rs` lit les 51 types de dégâts de `gameplay.json`. L'id est le rang
  alphabétique, vérifié par test contre l'ordre de `network.json`, celui que le
  client reçoit en configuration. Les étiquettes imbriquées (`#...`) sont résolues
  au chargement.
- `food.rs` lit les 44 aliments de `gameplay.json`. Les quatre seaux de poisson
  ont une valeur nutritive mais pas de composant `consumable` : ils ne se mangent
  pas. La saturation est déjà la quantité ajoutée, gardée en `f32` sans arrondi.
  Les effets des aliments sont portés tels quels et ne sont pas encore appliqués.
- `combat_tables.rs` lit `combat.json`, écrit par `datagen.py` : les composants de
  combat de 233 objets (attributs, arme, portée, estoc, charge, blocage,
  équipement, rareté). Un composant présent mais vide est gardé, car sa présence
  compte : `"weapon": {}` suffit à user une épée. `combat_traits` applique les
  composants de la pile par-dessus ceux de l'objet.
- Le filtre `type` de `blocks_attacks.damage_reductions` n'est pas lu : aucun
  objet du jeu ne s'en sert.
- `mth::atan2` est l'arc tangente tabulé du jeu. L'angle de `hurt_animation` s'en
  sert et multiplie par 57,2957763671875, pas par 180 / π.
- `player_combat_kill` : les champs du composant NBT ne sortent pas dans le même
  ordre que chez vanilla. Le test compare la taille (248 octets) et le contenu,
  pas l'ordre des clés, que le client ignore.

## Bruits de pas (`footsteps.json`, `footsteps.rs`)

- `footstep(état)` donne le son, le volume et la hauteur du bloc, avant le facteur 0,15 d'un pas. Le fichier
  groupe les 1 286 blocs en 117 sons ; `tools/footsteps.py` l'écrit depuis le relevé des sons du jeu.

## Ticks planifiés (`ticks.rs`) et propriétés physiques (`physics_tables.rs`)

- `WorldTicks` tient deux files, blocs et fluides. Ordre d'exécution : priorité, puis ordre de
  planification, à travers tous les chunks retenus ; dans un chunk, la date passe d'abord.
  `collect` retire au plus 65 536 ticks et garde la liste du tour (`runs_this_round`).
- Les ticks lus d'un fichier dorment, délai compris, jusqu'au premier tour où leur chunk est actif.
- `World::set_state` écrit sans prévenir personne ; `World::place_state` note aussi le changement
  dans le journal que la simulation du serveur relit ; `loaded_chunk` ne génère jamais.
- `fire_odds` lit `flammability.json` (chances d'allumage et de combustion) ; un état gorgé d'eau vaut 0.
- `physics_tables.rs` lit `physics.json` : fluide d'un état, faces porteuses, bloc remplaçable, tick
  aléatoire, résistance aux explosions, et `wall_blocks`, qui dit si deux formes ferment un passage.
  Pour la lumière : `light_emission`, `light_dampening`, `shades_face` (face pleine d'un bloc non opaque).

## Chiffrement (`crypt.rs`)

- `ServerKey` : paire RSA de 1024 bits à `e = 65537`, tirée du générateur du système. Le DER public
  est écrit à la main (préfixe fixe de 29 octets, module, exposant) : la feature `encoding` de `rsa`
  amènerait cinq crates pour cela.
- Un remplissage PKCS#1 v1.5 invalide ne remonte pas en erreur : `rsa` 0.10 rend un message de
  substitution (rejet implicite). `ServerKey::open` ouvre toujours les deux champs, exige un secret de
  16 octets et compare le défi en temps constant ; tout échec donne le même `None`.
  Avec le bon défi, la substitution fait 16 octets pour une clé sur cent : la session s'ouvre alors
  sur un secret que personne ne connaît. Un test ne doit donc pas exiger `None` dans ce cas.
- `StreamCiphers` : un flux AES/CFB8 par sens, vecteur initial égal au secret, jamais réinitialisé.
- `SharedSecret` n'a pas de `Debug`, celui de `EncryptionResponse` est masqué.
- `ProfileProperty` (`profile.rs`) : bornes de vanilla, 16 propriétés, nom 64, valeur 32767,
  signature 1024 caractères. `is_sendable` se vérifie à l'entrée, l'écriture ne tronque rien.
- Vecteurs des tests : NIST SP 800-38A F.3.7, et ceux recoupés avec `Cipher` et `BigInteger` de Java.

## Commandes (`commands/`, `commands.json`)

L'arbre est une donnée : `python -I tools/commands_tree.py <rapports> <captures> crates/verdigris-protocol/data/26.3`
le fabrique depuis `commands.json` du rapport officiel et les paquets captés à chaque niveau. `full_tree()` le
charge une fois. `Tree::restricted(&["time", "gamemode", "locate biome"])` garde les branches citées et ce vers
quoi elles redirigent. `Tree::payload(niveau)` rend le paquet `commands`, octet pour octet celui du jeu pour les
mêmes racines (`tests-data/commands/tree-*.bin`).

`Tree::read(ligne, niveau)` rend les étapes (`Stage`) ou une faute (`Fault`), dont `lines(ligne)` donne les lignes
du jeu, position comprise. Une redirection ouvre une nouvelle étape enracinée à sa cible : `tp @s 1 2 3` finit sur
le noeud `teleport targets location`. Un argument lu est une `Value` typée. Un type sans lecteur donne
`Value::Opaque`, que l'exécution refuse. Profondeurs de NBT et de sélecteurs bornées dans `snbt.rs`.

`tests-data/commands/reading.json` garde 1 919 lignes et la réponse de lecture du jeu, rejouées côté serveur.
`reading-gaps.txt` liste celles qui diffèrent encore : le test exige l'égalité exacte des deux ensembles, donc une
ligne corrigée se retire du fichier.

Complétion : `walk` jusqu'au curseur, `completed` donne le parent, `node_options` les propositions de chaque
enfant, `merge` le résultat en unités UTF-16. Les noeuds `ask_server` demandent leurs noms au serveur.
