# Notes du serveur Verdigris

## Configuration (`server.properties`)

- `ServerConfig::load` lit le fichier, complète les clés absentes et journalise chaque
  valeur avec sa source. Priorité : variable `VERDIGRIS_*`, fichier, défaut.
- Écart voulu avec vanilla : le fichier est modifié ligne par ligne, donc les
  commentaires et l'ordre survivent (vanilla 26.3 garde les clés inconnues mais trie
  tout et perd les commentaires, observé sur le jar).
- `white-list=true` et `gamemode=survival` quand la clé manque. Une valeur booléenne
  illisible garde le défaut : `white-list=flase` n'ouvre pas le serveur, alors que
  vanilla lit tout ce qui n'est pas `true` comme `false`.
- Les fonctions `run`, `run_with_config`, `run_with_store` et `run_with_registry` ne
  lisent pas `server.properties` : elles servent aux tests et aux bots, sans liste
  blanche. Un test qui a besoin du créatif ou d'un niveau de permission le demande par
  `PlayerRegistry::with_permissions(..).with_gamemode(..)`.
- Le seuil de compression est global au processus (`compression.rs`) parce que les
  trames diffusées sont construites une fois pour tous les joueurs.

## Fichier joueur (`players/data/<uuid>.dat`)

- Format vanilla 26.3 direct (NBT gzip, `nbtfile.rs` côté protocole, `playerdata.rs` ici).
  `read_player` et `write_player` ne touchent que les champs gérés ; la racine lue est
  gardée entière et réécrite, donc un champ d'une autre fonctionnalité n'est jamais perdu.
  Une fonctionnalité nouvelle ajoute ses champs dans ces deux fonctions.
- `read_stack` et `write_stack` sont le seul passage entre une pile et le NBT. Les composants
  sont écrits sous leur forme vanilla (`component_nbt.rs` côté protocole). Ce qui ne revient
  pas à l'octet près est ajouté dans la clé `verdigris:components` de l'entrée, que vanilla
  ignore ; elle est liée au `DataVersion` et prime à la relecture.
- Un composant du fichier sans forme réseau connue (prédicat, type inconnu)
  voyage avec la pile dans son `custom_data`, sous `verdigris:components`, et reprend sa
  place dans le fichier à la sauvegarde. Il n'a pas d'effet en jeu en attendant.
- Fichier illisible : renommé `.rejete` (puis `.rejete.1`, ...) et `.dat_old` essayé.
  Lecture partielle (objet inconnu, autre `DataVersion`, autre dimension) : l'original est
  copié à côté avant la première réécriture. Erreur d'accès au disque : `load` rend une
  erreur, l'appelant doit refuser le joueur au lieu d'écraser le fichier.
- Écarts : `Pos` absent donne le point d'apparition (vanilla : 0, 0, 0) ; `OnGround` est
  déduit du vol, le serveur ne suit pas le sol dans `PlayerState`.
- `recipeBook` porte le livre de recettes sous ses clés vanilla (`PlayerBook::read` et `write`) : recettes
  connues, surbrillances et huit réglages. Une recette inconnue est ignorée avec un message, un livre absent
  ou d'un autre type devient un livre vide. Le format a été relu par le `server.jar` officiel.
- Cycle (`persistence.rs`) : `open` au login avant la compression, `persist` après
  `run_play` quelle que soit la sortie (le curseur et la grille reviennent d'abord dans
  l'inventaire, le surplus tombe au sol), `ControlMsg::Save` toutes les 30 s. `PlayerState::save` vaut `None` sans
  `PlayerRegistry::with_player_store` : les serveurs des tests n'écrivent rien.
- La case du registre n'est libérée qu'après l'écriture. À l'arrêt, `disconnect_all` envoie
  `server_shutdown` puis attend un registre vide (5 s au plus) avant d'écrire les chunks.

## Listes d'administration (`access.rs`, `listfile.rs`, `dates.rs`)

- Même texte que vanilla (JSON indenté de 2 espaces, champs dans son ordre, `usercache.json`
  sur une ligne). Dates lues avec leur décalage et réécrites à l'identique, dates nouvelles
  en `+0000` : pas de fuseau local sans dépendance.
- Une liste illisible vaut une liste vide et le serveur démarre, comme vanilla. Le fichier
  reste en place, puis est copié en `.rejete` avant la première réécriture ; même règle si
  des entrées ont été ignorées. Si l'écriture échoue, le changement reste en mémoire.
- `writer` sérialise les écritures, `lists` n'est tenu que le temps d'une lecture ou d'une
  modification en mémoire. Appeler les fonctions qui écrivent depuis `spawn_blocking`.
- Le niveau courant d'une session suit `ControlMsg::SetPermission`, envoyé par
  `broadcast_permission_change` avec l'arbre et l'`entity_event`.

## Connexion chiffrée (`transport.rs`, `login.rs`)

- `ClientStream` enveloppe le socket et tient les deux flux AES. Tout octet d'une session passe par
  lui, dans les deux sens : les trames des autres tâches arrivent par la file du joueur et sont
  chiffrées au moment de l'écriture, les déconnexions aussi. Les modules l'importent sous le nom
  `TcpStream` pour ne pas toucher à une centaine de signatures ; un `tokio::net::TcpStream` à sa
  place ne compile pas.
- Ordre : `hello` du client, demande de chiffrement, `key`, bascule des deux sens, identité,
  contrôles d'entrée, compression, `login_finished`. Un refus part donc chiffré et non compressé.
- `LoginPolicy` (dans le registre) fixe le mode : clair, chiffré hors ligne, en ligne. La clé RSA
  est tirée au démarrage, seulement si le mode chiffre.
- Clé fausse, en double, hors séquence, suivie d'autres octets ou illisible : fermeture sans paquet,
  même journal « Protocol error » dans tous les cas, comme vanilla. Avant la configuration, une trame
  annoncée au-delà de 2048 octets est refusée dès son en-tête.
- Le délai de login (30 s, `ServerConfig::login_budget`) part de l'acceptation du socket et couvre
  tout jusqu'à `login_acknowledged` : `slow_login`. Il ne redémarre pas à chaque lecture.
- `gate.rs` compte par adresse les connexions qui n'ont pas encore de joueur en jeu, réseau /64 en
  IPv6 : 32 au plus (`verdigris-pending-per-address`, `0` pour aucune limite). Les suivantes sont
  fermées dès l'acceptation, sans paquet ni tâche, avec un seul avertissement par saturation. La place
  se libère à l'entrée en jeu ou à la fermeture : un joueur présent n'en tient aucune. Vanilla n'a pas
  de limite. Derrière un proxy tous les joueurs partagent une adresse, d'où le réglage.
- Le déchiffrement RSA sort des tâches réseau, 32 à la fois au plus, avec l'appel au serveur de
  sessions.
- Coût (2026-12-22, release, machine partagée) : 84 Mo/s par flux. Une vue complète de 289 chunks
  fait 1,5 Mo sur le fil, soit environ 18 ms ; mesurée 20 fois de bout en bout, médiane 416 ms en
  clair et 423 ms chiffrée.

## Comptes vérifiés (`accounts.rs`, `online-mode=true`)

- `hasJoined` est appelé avec le nom annoncé et le hash du secret, plus `ip` si
  `prevent-proxy-connections=true`. L'UUID et les propriétés viennent de la réponse, le nom reste
  celui du client, comme vanilla. Rien n'est créé avant la réponse : ni place, ni fichier, ni case.
- Tout doute est un refus, jamais un repli hors ligne. 204, 4xx, réponse illisible, sans `id` ou pour
  un autre nom : `unverified_username`. Autre code, réseau, TLS, délai (5 s par étape, 10 s en tout),
  propriétés hors limites : `authservers_down`. Un client qui parle ou part pendant l'appel est coupé.
- Plus strict que vanilla (sonde du jar 26.3) : il accepte un `name` absent ou différent, un 201, et
  suit les redirections. Il lit aussi l'adresse du service dans `discovery.minecraftservices.com`,
  ici elle est dans `session-server-url`.
- `ureq` ne passe par aucun proxy d'environnement et ne réessaie pas. Ses journaux et ceux de `rustls`
  sont bridés à `warn` (`log_filter`) : en `debug` ils écriraient l'adresse, donc le hash.
- Les propriétés (`textures` et sa signature) sont relayées telles quelles dans `login_finished` et
  `player_info_update` ; le client vérifie lui-même la signature.
- `/op`, `/ban` et `/whitelist add` d'un inconnu demandent son UUID à `profile-server-url`. Échec ou
  nom inconnu : `argument.player.unknown`, fichier inchangé. Hors ligne, aucun appel réseau.

### Passer un serveur de hors ligne à en ligne

L'UUID d'un joueur change (dérivé du nom, version 3, puis réel, version 4), et rien n'est converti.
Le démarrage avertit si le monde contient des fichiers joueurs de version 3 :

- fichier joueur : chacun repart de zéro. L'ancien fichier reste sur le disque sous l'UUID hors
  ligne ; le renommer avec le nouvel UUID, serveur arrêté, rend l'inventaire ;
- `ops.json`, `whitelist.json` : les anciennes entrées ne donnent plus aucun droit. Un avertissement
  les compte au démarrage. Refaire `/op` et `/whitelist add`, retirer les anciennes à la main ;
- `banned-players.json` : les anciens bans ne bloquent plus personne, à reposer. `banned-ips.json`
  n'est pas concerné ;
- `usercache.json` : une entrée à UUID hors ligne est ignorée en mode en ligne, sinon `/ban` viserait
  le mauvais joueur. Une commande de retrait vise d'abord l'entrée vérifiée ;
- `VERDIGRIS_OPS` reste une liste de noms : le nom est alors vérifié, mais il suit le compte qui le
  porte. Préférer `ops.json`.

Revenir hors ligne fait le chemin inverse et rouvre l'entrée à n'importe quel pseudo.

## Contrôles à l'entrée (`login_control.rs`)

- `admit` passe après la validation du nom et avant la compression et la lecture du fichier
  joueur : un refus compressé s'affiche comme une erreur de protocole. Ordre : ban, liste
  blanche, ban d'adresse, serveur plein. Sans `with_access` (serveurs des tests), seul le
  remplacement du doublon s'applique.
- `Seats` compte les logins en cours avec les joueurs. La place est prise sous verrou, rendue
  par `Drop`, échangée contre la case du registre par `Seat::settle`. Ordre des verrous :
  places, puis registre.
- Doublon : l'ancien reçoit `duplicate_login`, le nouveau attend que sa case se libère, donc
  que son fichier soit écrit (2 s au plus, sinon la session est retirée d'office). Deux
  logins en cours : le dernier gagne. `PlayGuard` et `ControlMsg::Save` vérifient
  l'`entity_id` : une session remplacée ne touche plus à la case ni au fichier.
- Écarts : l'adresse bannie est comparée entière (vanilla coupe au premier `:` et ne bannit
  pas une IPv6) ; un joueur qui se remplace lui-même n'est pas compté sur un serveur plein.

## Commandes (`commands/`)

Une ligne tapée par un joueur ou reçue par RCON devient un `Order` posé au guichet (`desk.rs`), une seule tâche
qui les exécute une par une dans l'ordre d'arrivée. `run.rs` lit la ligne sur l'arbre, trouve l'exécuteur dans
`table.rs` et l'appelle avec un `Call`. Un seul code sert aux joueurs et à RCON : seule la `Source` change.

### Ajouter une commande

1. `table.rs` : une ligne `("racine", |call| Box::pin(famille::commande(call)))`. La racine et ses alias (`ALIASES`)
   entrent dans l'arbre envoyé et accepté. Pour ne livrer qu'une branche, écrire son chemin : `"locate biome"`.
2. `commands/<famille>.rs` : `pub(super) async fn commande(call: &Call) -> Outcome`.
3. `english.rs` : le texte anglais de chaque clé neuve, pris dans le jeu corrigé par `deprecated.json`.
4. `suggest.rs` (`KNOWN`) : les propositions d'un noeud `ask_server`, s'il y en a.
5. `tests-data/commands/` : ses lignes du banc officiel ; en retirer de `replay-gaps.txt` ce qui répond enfin.

```rust
("clear targets", |call| Box::pin(players::clear(call))),

pub(super) async fn clear(call: &Call) -> Outcome {
    let targets = call.players("targets").await?;
    let mut removed = 0;
    for being in &targets {
        let emptied = call.realm.visit(being, |host| {
            Box::pin(async move {
                let slots = &mut host.session.player.inventory.slots;
                slots.iter_mut().filter_map(Option::take).count() as i32
            })
        });
        if let Some(emptied) = emptied {
            removed += emptied.answer().await.unwrap_or(0);
        }
    }
    if removed == 0 {
        return Err(Fault::new("clear.failed.multiple"));
    }
    call.announce_count("commands.clear.success", &targets, &[Arg::Int(removed)]);
    Ok(removed)
}
```

- `call.route()` est le chemin des noeuds lus, sans les valeurs : `time of clock set time`, `weather rain duration`.
- `call.given::<T>("nom")` rend un argument absent en `None`, `call.need` échoue. Les types sont dans `taken!`.
- `entities`, `players`, `entity`, `player`, `myself` résolvent les cibles et portent les messages d'échec du jeu.
- `Outcome` : l'entier du jeu (`execute store`, `return`), ou une `Fault`. `tell` parle à l'auteur, `announce` aussi
  aux autres opérateurs, `announce_count` choisit `.single` ou `.multiple`. Rien à écrire pour un échec.
- `run::perform(&realm, source, ligne)` exécute une ligne depuis une autre commande et rend son résultat, `None` pour
  un échec. `Source` se clone : changer `pos`, `entity`, `level`, `silent` suffit à changer de point de vue.

### Ce qu'une commande peut attendre

- L'état d'un joueur n'appartient qu'à sa tâche. `realm.visit(being, ...)` y envoie un message exécuté avec `Host`
  (session, socket) ; `answer()` rend la valeur, ou `None` au bout de 2 s ou si le joueur part. Pour plusieurs
  joueurs, un seul délai : `reply.wait(jusqu_a)`. Un message non commencé à l'échéance d'`answer` est retiré.
- `realm.simulate(|simulation| ...)` s'exécute dans la boucle du monde, entre deux ticks.
- Un disque ou un service lent : `spawn_blocking`. Il retient les commandes suivantes, comme le jeu, pas les joueurs.
- La tâche d'un joueur n'attend jamais le guichet : dans un `visit`, ne poser ni `Order` ni autre `visit`. Aucun
  verrou du registre tenu pendant un `await`.
- Un joueur qui vient de taper une commande retient ses paquets suivants 100 ms au plus (`Queue::holds_back`) : son
  geste arrive après l'effet de sa commande. Au-delà de 256 commandes en attente il n'est plus lu.
- Une commande qui panique répond `command.failed` et le guichet continue.

### Sélecteurs et entités

`crowd.rs` réunit joueurs et entités en `Being`. L'ordre d'arrivée (`rank`) départage les distances égales. `@e` et
`@n` ignorent les joueurs morts, `@a`, `@p`, `@r`, `@s` et un nom les gardent. `nbt=` lit `realm.portray`, qui ne
montre que ce que Verdigris enregistre. `shift` et `kill` traitent toute entité, créature, objet, orbe, flèche, bloc
qui tombe et TNT compris. Reste à remplir par les lots suivants : `scores`, `team`, `tag` des joueurs, `predicate` et
les identifiants inconnus d'`advancements`.

### Administration

- Un nom est cherché parmi les connectés, puis dans `usercache.json`, sinon au service de profils en mode en ligne.
  Hors ligne, un nom inconnu devient le profil hors ligne du nom tel que tapé : `whitelist add Axel` autorise `Axel`
  avant sa première visite. `deop`, `pardon` et `whitelist remove` cherchent d'abord dans leur liste.
- `/save-all` attend l'écriture des chunks et de chaque joueur, avec un délai. `/stop` sort de la boucle comme `Ctrl+C` :
  le guichet se ferme, puis tout est écrit. `closing.rs` retient l'arrêt tant qu'un joueur expulsé lit sa raison.
- Une expulsion part pendant la commande : « a quitté la partie » arrive avant la suite de la ligne.
- `login_control::refusal` est revu juste avant l'entrée en jeu : un ban posé pendant le chargement compte.
- Écarts : hors ligne, le jeu demande quand même le nom au service de profils, ici jamais de réseau, et il met un nom
  inconnu en minuscules, ce qui rend l'ajout sans effet (`LOWERED_NAMES` dans `replay.rs`) ; `/deop` ne retire
  pas un nom de `VERDIGRIS_OPS`, qui garde son niveau.

### Tests

`tests-data/commands/replay-rcon.json`, `replay-player.json` et `replay-state.json` (état du monde) sont les réponses
du serveur officiel, rejouées par `commands/tests/replay.rs` sans tick ; `replay-gaps.txt` liste les lignes d'autres
lots, non comparées.
`completions.json` garde 156 complétions officielles reçues par un opérateur de niveau 4.
`results.json` garde les résultats entiers. `Bench` ouvre un registre et de vraies sessions sur une socket locale.

## Règles du jeu (`rules.rs`, `ledger.rs`)

`registry.rules` garde les 58 règles : une table (nom, genre, bornes, valeur de départ) et un entier atomique chacune,
lu sans verrou par `allows(Rule::Pvp)` ou `number(Rule::RandomTickSpeed)`. `with_rule` les pose avant l'ouverture du
monde ; ce que dit `data/minecraft/game_rules.dat` l'emporte. Une valeur hors bornes ou d'un autre genre est ignorée
avec un avertissement, une règle inconnue est gardée telle quelle.

`Ledger` est le fichier `.dat` d'un magasin du monde : champs inconnus gardés, fichier illisible renommé en `.rejete`,
écriture par fichier temporaire, et seulement si le contenu a changé. `Saver` les écrit avec les chunks
(`save_ledgers`).

`respawn_radius` part à 0 (10 dans le jeu). Au-delà de 16 384, `random_tick_speed` est lu et affiché mais ne compte
que pour 16 384 : le jeu, à 2147483647, ne répond plus.

Un tick lit une copie des 58 valeurs (`RuleSet`), prise une fois : `Conditions.rules` pour la simulation,
`Moment.rules` pour les créatures, `PlayerState.rules` et `vitals::Rules.set` pour un joueur. Une règle nouvelle se lit
là, et se teste avec `RuleSet::default().with(règle, valeur)`.

| Règle | Où elle agit |
|---|---|
| `advance_time` | `tick_time`, vitesse 0 dans `set_time` |
| `advance_weather` | `tick_weather` : compteurs figés, le ciel finit son passage |
| `block_drops` | minage, blocs qui cèdent, porte cassée par un zombie |
| `drowning_damage`, `fall_damage`, `fire_damage` | `vitals::Rules::spares`, joueurs seulement |
| `entity_drops` | blocs qui tombent |
| `fire_spread_radius_around_player` | `Conditions::fire_spreads_at` |
| `immediate_respawn`, `reduced_debug_info` | paquets, à la connexion et au changement |
| `keep_inventory` | `death::settle`, `respawn::renew` |
| `lava_source_conversion`, `water_source_conversion` | `fluids::settled` |
| `limited_crafting` | paquets, case résultat vide si la recette est inconnue |
| `log_admin_commands`, `send_command_feedback` | `Source::announce`, `Call`, `gamemode` |
| `max_entity_cramming` | `step::shove_neighbors` |
| `mob_drops` | butin, équipement, têtes et points d'une créature, points d'une naissance |
| `mob_explosion_drop_decay`, `tnt_explosion_drop_decay` | `Charge::breaks` |
| `mob_griefing` | creepers (blocs et objets au sol), portes, herbe broutée, œufs, terre labourée, neige poudreuse, ramassage |
| `natural_health_regeneration` | `Vitals::digest`, soins et faim en paisible |
| `pvp` | coups et flèches entre joueurs |
| `random_tick_speed` | `simulation/ticking.rs` |
| `respawn_radius` | `landing.rs` : colonnes essayées autour du point du monde |
| `show_death_messages` | écran vide, rien dans le chat |
| `spawn_mobs`, `spawn_monsters` | naissances, renforts ; la première aussi à la création d'un chunk (`Peopled`) |
| `spectators_generate_chunks` | `ChunkFlow.explores` : seuls les chunks déjà chargés partent |
| `tnt_explodes` | mèche, chaîne, briquet (message, feu à côté) |
| `universal_anger` | `drives/avenge.rs` : un joueur agresseur est ignoré |

Lues, bornées, sauvées et affichées, mais sans effet faute de mécanisme : `allow_entering_nether_using_portals`,
`block_explosion_drop_decay`, `command_block_output`, `command_blocks_work`, `elytra_movement_check`,
`ender_pearls_vanish_on_death`, `forgive_dead_players`, `freeze_damage` (branchée, mais un joueur ne gèle pas),
`global_sound_events`, `locator_bar`, `max_block_modifications`, `max_command_forks`, `max_command_sequence_length`,
`max_snow_accumulation_height`, `player_movement_check`, `players_nether_portal_creative_delay`,
`players_nether_portal_default_delay`, `players_sleeping_percentage`, `projectiles_can_break_blocks`, `raids`,
`show_advancement_messages`, `spawn_patrols`, `spawn_phantoms`, `spawn_wandering_traders`, `spawn_wardens`,
`spawner_blocks_work`, `spread_vines`.

## Météo (`weather.rs`, `registry/heavens.rs`)

- `data/minecraft/weather.dat` garde trois compteurs et deux drapeaux. Tant que `clear_weather_time` est positif, il
  décroît seul et tient les deux autres à 1 : la pluie et l'orage arrivent ensemble à sa fin. Sinon `rain_time` et
  `thunder_time` décroissent, basculent leur drapeau à 0, et sont tirés au tick suivant.
- Durée tirée : 12 000 à 24 000 ticks de pluie, 3 600 à 15 600 d'orage, 12 000 à 180 000 de répit.
- Le ciel suit les drapeaux de 0,01 par tick. Chaque pas part à tous (`game_event` 7 et 8) ; la pluie commence quand son
  niveau passe 0,2 (`game_event` 1, puis 7 et 8) et cesse quand il y redescend (2). L'orage compte pour
  les monstres si pluie × orage dépasse 0,9. `weather` ne fait que poser les compteurs : le ciel part au tick suivant.
- Un joueur qui entre ou réapparaît sous la pluie reçoit les niveaux du moment (`greeting`). Un monde relu a son ciel
  déjà établi.
- `tests-data/weather-veils.json` : assombrissement, pluie et orage relevés tick par tick sur le serveur officiel, à trois
  heures du jour, rejoués par `sky.rs`.
- Manquent : la foudre, la pluie qui éteint le feu, la neige qui s'accumule.

## Heure et `level.dat` (`time.rs`, `registry/heavens.rs`, `registry/level_data.rs`)

- `data/minecraft/world_clocks.dat` garde les deux horloges : total, fraction de tick, vitesse, pause. Les trois
  derniers sont absents à leur valeur ordinaire. Une vitesse hors de 0,00001 à 1000 redevient 1.
- `level.dat` garde le temps de jeu (`Time`), qui sert de base aux ticks planifiés : `run_core` le donne à
  `world.ticks()` avant le premier tick. La difficulté y est écrite pour le jeu ; sa valeur vient de `server.properties`,
  et son verrou vaut s'il est dans `level.json` ou dans `level.dat`.
- `level.dat` est créé au premier démarrage du monde. Le générateur et la graine restent dans `level.json` :
  `world_gen_settings.dat` n'est ni lu ni écrit, le jeu n'ouvre donc pas seul un monde né ici.

## Points d'apparition (`landing.rs`, `commands/landing.rs`)

- Le point du monde est lu dans `level.dat` (`spawn`). Absent, il est calculé une fois (`spawn_position`, colonne 0, 0)
  à la première demande, puis sauvé. Dans une autre dimension, il est gardé dans le fichier sans être suivi.
- `Home` est le point d'un joueur (`respawn` de son fichier). `Forced` vaut sans lit : la case et celle du dessus
  doivent être ni solides ni liquides, ou un panneau, une bannière, une plaque. Sinon le joueur est prévenu
  (`game_event` 0), son point est effacé et il revient au point du monde. `Unread` (lit, ancre, autre dimension) est
  gardé tel quel et ne sert pas.
- `land` rend l'arrivée d'un nouveau joueur et la réapparition : la surface de la colonne du point, pas le point
  lui-même. Si la surface est liquide ou encombrée, il monte puis redescend depuis le point ; c'est aussi ce que fait
  le mode par défaut aventure. `tests-data/landings.json` : 24 arrivées et 16 points
  forcés relevés sur le serveur officiel.
- `respawn_radius` tire une colonne de départ, essaie les autres par pas de 17, 1 024 au plus : au-delà d'un rayon
  de 15, seules les premières rangées servent, comme dans le jeu.

## Mode par défaut et graine

- `defaultgamemode` change le mode des nouveaux joueurs jusqu'à l'arrêt : il est écrit dans `level.dat` (`GameType`),
  mais la clé `gamemode` reprend la main au démarrage.
- `force-gamemode=true` impose ce mode : à l'arrivée (`PlayerState::take_mode`, avant les paquets de jeu) et aux
  connectés quand la commande passe. Le résultat compte les joueurs changés, 0 sans la clé ; ils ne sont pas prévenus.
- `seed` rend les 32 bits bas de la graine et n'annonce rien aux autres opérateurs.

## RCON (`rcon.rs`, `english.rs`)

- `rcon.rs` : lecture tolérante au découpage, longueur acceptée de 10 à 4106 vérifiée avant d'attendre le corps,
  32 clients au plus, 30 s pour s'authentifier. Un mauvais mot de passe annule une authentification précédente. La
  comparaison ne dépend que de la longueur reçue. Un `/` de tête est retiré, un seul.
- La source est nommée `Rcon`, niveau 4, au coin du bloc d'apparition. Sa réponse colle les lignes sans séparateur.
- `english.rs` rend les clés en anglais, positions `%1$s` et nombres compris. Clé sans entrée : `cle[arg1, arg2]`.
- À l'arrêt, `RconTask::close` laisse finir la réponse en cours (1 s) : `stop` répond avant la fermeture.

## Commande /give

- Chaque pile entre dans l'inventaire et montre un faux objet que tous voient un tick (`ItemEntities::flash`), ou tombe
  devant le joueur, réservée à lui. En créatif le surplus disparaît, comme dans le jeu.
- Au-delà de 100 piles, aucun inventaire n'est modifié. La taille de pile est celle de la pile donnée,
  composants compris ; un objet à la fois usable et empilable est refusé (`ItemInput::check`).

## Envoi des chunks (`chunk_flow.rs`, `chunk_view.rs`)

- La boucle du joueur n'attend jamais un chunk. `ChunkFlow` tient la file des chunks voulus, du plus proche
  au plus lointain, et trois étapes : génération (tâche bloquante), encodage et compression du lot (tâches
  bloquantes), écriture. Les fins d'étape arrivent par `select!` comme les autres événements.
- Rythme de vanilla, relevé sur le serveur officiel avec un client qui tait ses réponses : un premier lot de
  9 chunks et rien d'autre avant la première réponse, puis dix lots au plus en attente. Chaque réponse porte
  le nombre de chunks par tick voulu, plafonné à 64 ; en dessous de 1, les fractions se cumulent (0,3 : un
  chunk tous les quatre ticks).
- L'entrée en jeu ne précède plus l'envoi du terrain : le joueur est inscrit, puis les chunks arrivent. Un
  test qui veut un joueur « arrivé » attend la fin d'un lot (0x0B), pas la liste des joueurs.
- `aim` recalcule la file à chaque changement de centre ou de distance. Un chunk encodé mais sorti de la
  vue entre-temps n'est pas écrit.
- `ClientStream` n'attend pas non plus le client : `write_all` écrit ce que le socket accepte, garde le reste
  et le vide pendant les lectures. Un client qui ne lit plus reste donc soumis au contrôle de présence, qui
  l'exclut ; avant, il bloquait sa boucle sans fin. `flush` et `shutdown` vident ce qui attend, sous
  `CLOSE_BUDGET`. Conséquence : une coupure se voit à la lecture suivante, pas forcément à l'écriture.

## Distance de vue (`chunk_view.rs`)

- `view-distance` et `simulation-distance` valent 10. La première est ramenée entre 2 et 32 ; la seconde n'a
  pas de minimum (0 : le chunk du joueur seul, négative : rien ne vit). La distance de vue d'un joueur est celle
  de son client, ramenée entre 2 et celle du serveur ; un client qui n'envoie pas ses réglages a 2.
- Un chunk est dans la vue si `max(0, |dx| - 2)² + max(0, |dz| - 2)² < distance²` (`view::in_view`) : 49
  chunks à 2, 329 à 8, 473 à 10. Règle ajustée sur les ensembles relevés sur le serveur officiel pour les 31
  distances (`tests-data/chunk-views.json`, `tools/oracle_chunks.py`). Pas de marge : un chunk qui sort de la vue
  est oublié tout de suite.
- Le paquet de connexion annonce la distance du serveur, pas celle du joueur. Un déplacement envoie le centre,
  les oublis, puis les chunks ; un changement de réglage, les oublis et les chunks seulement.
  `set_chunk_cache_radius` et `set_simulation_distance` ne partent que si le serveur change ses propres
  distances en marche, ce que Verdigris ne fait pas.
- Simulation, relevée sur le jar : ticks aléatoires et entités (objets, orbes) jusqu'à la distance de
  simulation, ticks planifiés et fourneaux un chunk plus loin, en carré, quelle que soit la distance du client.
- Écarts : vanilla annonce la valeur brute du fichier à la connexion, ici la valeur bornée. Vanilla charge les
  chunks jusqu'à la distance du serveur, ici seulement ceux qu'un joueur reçoit : avec un client réglé plus bas
  que la distance de simulation, les chunks au-delà de sa vue ne vivent pas.

## Ordonnancement de la génération des chunks

- Le cache de `World` (verdigris-protocol) stocke un slot `OnceLock` par coordonnée : le
  verrou global n'est tenu que pour obtenir ou insérer le slot, la génération se fait hors
  verrou, et deux demandes concurrentes du même chunk ne déclenchent qu'une génération.
- Borne de concurrence DANS `World` (`with_generation_limit`, compteur sous `Mutex` et
  `Condvar`) : seul le thread qui initialise un slot prend un permis, pendant le calcul. Le
  serveur fixe `max(1, available_parallelism - 1)` permis.
- Écarté après mesure : un sémaphore async pris dans la tâche du joueur avant
  `spawn_blocking`. Les joueurs qui attendaient le même chunk gardaient chacun un permis,
  et la boucle d'envoi attendait un permis avant d'envoyer des chunks déjà prêts : 64
  générations en 30 s, 6613 chunks reçus (régression).
- Génération en parallèle (`chunk_flow::grow`) : une tâche bloquante par chunk. Un chunk est toujours en
  route par joueur ; les suivants (64 au plus) ne partent que si un cœur est libre (`SPARE_CORES`),
  donc un joueur seul prend toute la machine et cent joueurs se la partagent.
- `LANES` borne l'encodage à la moitié des permis de génération. Sans cette borne, cent compressions
  affament les workers async (monde plat, 100 joueurs : premier chunk p95 à 1,49 s).
- Un joueur attend son premier permis dans la file du sémaphore, qui est équitable (`queue_up`), et choisit
  ses chunks quand il l'obtient ; les permis suivants se prennent sans attendre, trois chunks chacun, huit au
  plus s'il en manque. Écarté après mesure : essayer une fois par tick sans faire la queue (100 joueurs,
  terrain neuf : premier chunk p95 à 777 ms contre 260). Un lot par tick, sauf s'il a été écourté faute de
  permis.

### Mesure (2026-12-23, release, 12 cœurs)

Un joueur, vue 10, 473 chunks, du login au dernier chunk :

| variante | terrain neuf | terrain déjà généré |
|---|---|---|
| génération d'avant | 23,7 s | non mesuré |
| génération nouvelle, chunks un par un | 3,9 s | 0,54 s |
| génération nouvelle, préparation en parallèle | 3,1 s | 0,07 s |
| envoi par lots au rythme du client (64 par tick) | 2,9 s | 0,42 s |

100 bots à 50/s, vue 8, marche 4 blocs/s, 12 s :

| générateur | variante | échecs | premier chunk p50 | p95 | chunks reçus |
|---|---|---|---|---|---|
| noise | génération d'avant | 35 | 42 ms | 1 934 ms | 12 220 |
| noise | nouvelle, un par un | 0 | 9 ms | 121 ms | 66 963 |
| noise | nouvelle, en parallèle | 0 | 20 ms | 153 ms | 67 264 |
| flat | un par un (2 mesures) | 0 | 126 à 233 ms | 772 à 1 095 ms | 62 989 à 67 873 |
| flat | en parallèle (2 mesures) | 0 | 8 à 9 ms | 12 à 14 ms | 64 210 à 64 979 |

Mêmes 100 bots, préparation en parallèle contre envoi par lots (deux passes dans la même minute) :

| générateur | variante | premier chunk p50 | p95 | vue complète p50 | p95 |
|---|---|---|---|---|---|
| noise | en parallèle | 20 ms | 140 ms | 7,3 s | 8,3 s |
| noise | par lots | 79 ms | 260 ms | 5,9 s | 6,8 s |
| flat | en parallèle | 8 ms | 79 ms | 2,5 s | 2,8 s |
| flat | par lots | 37 ms | 74 ms | 2,2 s | 2,4 s |

Les bots demandent 25 chunks par tick. Le total de chunks reçus baisse (63 246 à 43 506 sur noise) : ceux qui
sortent de la vue avant leur tour ne partent plus.

Limite actuelle sur terrain neuf : la décoration, 3,3 ms par chunk sous un verrou unique. À cent joueurs au même
endroit, chacun encode pour lui les mêmes chunks : une trame partagée par chunk serait le gain suivant.

### Mesure (2026-11-05, release, 20 cœurs, verdigris-bots : 100 bots à 50/s, rayon 8, marche 4 blocs/s, 30 s)

| générateur | variante | premier chunk p50 | p95 | chunks reçus |
|---|---|---|---|---|
| noise | avant (cache de biomes seul) | 211 ms | 556 ms | 22 455 |
| noise | après | 11 ms | 474 ms | 23 451 |
| flat | avant (3 mesures) | 36 à 59 ms | 116 à 242 ms | 31 900 |
| flat | après (3 mesures) | 46 à 91 ms | 205 à 355 ms | 31 900 |

## Décoration côté serveur (générateur noise)

Le générateur `noise` passe par `DecoratedGenerator` : chaque chunk émis contient le
terrain puis les décorations (minerais, végétation, arbres, gel) dans les états
protocole. Le générateur `flat` reste inchangé.

### Séquence d'émission d'un chunk C

1. Sous verrou, `EmissionPlan::new(C)` (crate worldgen, `feature/schedule.rs`) donne les
   décorations encore à faire avant d'émettre C, dans l'ordre, et les terrains qu'elles touchent
   (le 3x3 de chacune).
2. S'il manque des terrains : la génération réserve ceux qui ne le sont pas déjà (`building`),
   relâche le verrou, les remplit en parallèle, les insère et refait le plan. Si tous ceux qui
   manquent sont réservés ailleurs, elle attend (`Condvar`).
3. Plus rien ne manque : dans le même tenu de verrou, décorations dans l'ordre du plan, copie des
   états et biomes de C (état 0 = air), libération du prototype de C.

### Ordre fixe entre chunks

- Deux décorations à distance de Tchebychev 1 ou 2 ne donnent pas le même résultat selon laquelle
  passe la première ; à 3 ou plus elles sont indépendantes (spec 10 §1.3). Vanilla suit l'ordre de
  ses tâches, donc le joueur. Ici chaque chunk a un rang, lu dans une table 4x4 sur
  `(x mod 4, z mod 4)`, et ne se décore qu'après tous ses voisins de rang inférieur à distance 2.
  Le résultat ne dépend donc que de la graine : ni du trajet, ni du nombre de joueurs, ni d'un
  redémarrage entre deux chunks voisins.
- Coût : un chunk isolé demande au plus 52 décorations et 96 terrains (9 et 25 sans ordre fixe),
  une vue de rayon 8 672 terrains (441). C'est du travail avancé, pas perdu : chaque chunk n'est
  rempli et décoré qu'une fois. La table vient d'une recherche ; 96 et 672 sont les meilleures
  valeurs trouvées, les périodes 3, 5 et 6 font moins bien.
- Une lecture à plus d'un chunk du centre rend de l'air, chargé ou non (`TerrainRegion`) : sinon
  le résultat dépendrait des prototypes présents. Aucune n'a été relevée sur 245 décorations.

- L'écart avec un monde vanilla vient de là. Sur 1172 chunks (`generated_entities` comparé au monde du
  jar), les coffres, générateurs et sables suspects diffèrent dans 4 chunks, soit 3 donjons sur 80 chunks
  occupés. Pour chacun des trois, décorer les mêmes chunks dans un autre ordre redonne le contenu exact
  de vanilla, graines comprises (autour de l'un d'eux, seul le sculk des chunks voisins change).
  `tests-data/oracle-coffres/generes.json` garde 29 de ces chunks, tous identiques.

### Invariants

- Un seul `Mutex`. La décoration est sérialisée sous verrou, seul le terrain est parallèle.
- C émis ⟹ son 3x3 est décoré ⟹ aucune décoration à venir ne lit ni n'écrit C (`WRITE_RADIUS = 1`).
  Son prototype est donc libéré tout de suite.
- Pas de double décoration : le plan ne contient aucun chunk de `decorated`.
- Mémoire : restent les prototypes de la frontière (environ 0,2 Mo chacun, 383 pour une vue de
  rayon 8, 152 sans ordre fixe). Au-delà de `RESIDENT_LIMIT` (4096), tout l'état est oublié et la
  suite se recalcule à l'identique. Chaque oubli suit une émission : pas de blocage possible.
- Un chunk déjà émis et redemandé passe aussi par cet oubli : il revient à l'identique, au prix
  d'un chunk isolé. `World` garde ses chunks, donc cela n'arrive pas aujourd'hui.

### Hors périmètre

- Aucun prototype n'est conservé sur disque.
- Un coffre ou un générateur d'un chunk enregistré avant le format 4 reste vide.
- Structures et features non écrites (`Unimplemented`) ne posent rien.
- Aucun calcul d'éclairage nouveau n'est introduit par la décoration.
- Les erreurs de remplissage de terrain insèrent un prototype d'air (biomes normaux)
  traité comme un succès, en parité avec le chunk d'air déjà renvoyé auparavant. Une
  erreur de décoration est journalisée, conserve les poses déjà faites, inscrit le
  chunk dans `decorated` et laisse la génération se poursuivre.

### Correspondance d'états worldgen → protocole (D5)

- Le worldgen et le protocole dérivent leurs identifiants d'état du même
  `blocks.json` (26.3). Un état worldgen est donc identique à l'état protocole de même
  bloc : la traduction `wg_to_proto` est l'identité, et `emit_column` copie les états du
  prototype directement dans la colonne (état 0 = air). Aucun remappage explicite.
- Le test `worldgen_protocol_state_correspondence` vérifie pour chaque bloc matériel que
  `default_state_id` (worldgen) égale `default_state_of_name` (protocole). Toute
  divergence future devrait être codée explicitement et listée ici.

### Banc D8 (2026-11-05, même protocole : noise, 100 bots à 50/s, rayon 8, 30 s, 20 cœurs)

| variante | premier chunk p50 | p95 | chunks reçus |
|---|---|---|---|
| sans décoration (master) | 9 à 11 ms | 474 à 500 ms | ~23 600 |
| décoration, terrains du 5x5 remplis en séquence | 2566 ms | 4265 ms | 12 867 |
| décoration, terrains réservés et remplis en parallèle | 12 ms | 790 à 895 ms | 17 900 à 18 200 |

- Remplissage du terrain : sous le verrou, une génération réserve (`building`) les terrains qu'elle
  calcule ; ceux réservés par une autre génération sont attendus (`Condvar`), jamais recalculés.
  Les terrains réservés sont remplis en parallèle hors verrou (`thread::scope`, au plus
  `TERRAIN_WORKERS = 16` threads). Un garde `Claim` libère les réservations si un remplissage
  panique, pour qu'aucune génération n'attende indéfiniment.
- Coût restant de la décoration (environ -25 % de chunks reçus, p95 sous la seconde) : 25
  terrains par chunk au démarrage et un verrou de décoration unique. Piste suivante si besoin :
  décorer hors du verrou global les chunks dont les 3x3 ne se recouvrent pas.
- Ces chiffres datent d'avant les arbres et l'ordre fixe, voir la mesure suivante.

### Arbres et ordre fixe (2026-12-22, release, 20 cœurs, machine partagée avec d'autres bancs)

| une vue de rayon 8, 19 demandes à la fois | premier chunk | vue complète |
|---|---|---|
| avant, ordre d'arrivée | 1,2 à 2,0 s | 8 à 10 s |
| ordre fixe, `TERRAIN_WORKERS = 8` | 3,2 à 4,9 s | 15 à 19 s |
| ordre fixe, `TERRAIN_WORKERS = 16` | 2,2 à 4,2 s | 13 à 16 s (un tour à 34 s) |

| même banc à 100 bots, deux tours chacun | premier chunk p50 | p95 | chunks reçus |
|---|---|---|---|
| arbres, ordre d'arrivée | 1,5 à 1,8 s | 2,8 à 3,0 s | 10 380 à 12 400 |
| arbres, ordre fixe | 1,9 à 2,1 s | 3,2 à 3,4 s | 27 600 à 31 794 |

- Le surcoût est celui des 672 terrains au lieu de 441, il se paie à l'arrivée d'un joueur. Une fois
  la frontière remplie, la moitié des chunks demandés sortent en moins de 5 ms.
- Décoration seule, par chunk, un fil, minimum de 9 passes, moyenne de 49 chunks par biome :
  1,3 à 2,9 ms avec les 154 features écrites, dont 1,4 ms au plus pour les arbres et la
  végétation haute. Le terrain en demande 60 à 115.

- Les cinq tests coûteux de `decoration.rs` sont `#[ignore]` en debug et ne tournent ni dans
  la porte ni en CI : `cargo test --release -p verdigris-server decoration -- --include-ignored`.

## Diffusion des changements de bloc

- Une session écrit par `player::write_tracked`, donc `World::place_state`, qui note le changement et son
  auteur (`PlayerState::entity_id`) dans un journal. La boucle du monde le relit au tick suivant et
  envoie l'état courant à tous les joueurs dont `Slot.sent_chunks` contient le chunk : un
  `block_update` pour un changement dans la section, un `section_blocks_update` au-delà. La boucle du
  monde est la seule à diffuser : l'ordre de ses trames suit celui des états.
- L'auteur ne reçoit que sa réponse directe (`updates` puis `BLOCK_CHANGED_ACK`), sauf si autre chose a
  touché la case dans le même tick ou dans les 20 à 40 ticks précédents (eau, lave, autre joueur) :
  une trame plus ancienne peut encore attendre dans sa file, il reçoit alors aussi l'état final.
- Une écriture sans effet (casse d'air, pose refusée, hors monde) n'entre pas au journal.
- Après l'état, chaque case changée qui porte une bannière, une tête, une balise, un pot, une statue ou un
  générateur envoie son `block_entity_data` à tous ceux qui ont le chunk, l'auteur compris, comme vanilla.
- `diffuse_block_changes` ne sert plus qu'aux fourneaux, qui changent d'état dans la boucle du monde.
- Chunk en route (`Slot.coming_chunks`) : un chunk y entre AVANT d'être encodé et en sort quand il est
  écrit (`settle_chunks` le passe alors dans `sent_chunks`). Un changement lu par l'encodage est dans le
  chunk ; un changement postérieur trouve le chunk « en route » et part dans la file du joueur. L'auteur
  du changement le reçoit aussi dans ce cas, avec la trame complète : son client n'avait pas le chunk
  pour prédire.
- La file du joueur n'est pas vidée tant qu'un lot s'encode (`rx.recv()` coupé dans le `select!`,
  `deliver_queued` rend la main) : la trame d'un changement part donc toujours après son chunk, sinon le
  client l'ignore. L'attente se compte en millisecondes et ne touche ni les paquets reçus ni les ticks.
- `tests/arrivee.rs` le vérifie de bout en bout : huit joueurs vont et viennent pendant que quatre autres
  creusent sous de l'eau, et le terrain reconstruit par chacun est comparé, bloc à bloc, à celui d'un
  témoin arrivé après. Retirer l'une des deux règles laisse trois à cinq blocs faux.
- Les fissures d'un joueur qui s'en va s'effacent chez tous ceux qui les voyaient (32 blocs), pas
  seulement chez ceux qui voyaient le joueur.
- Manquent : l'événement 2001 quand un joueur casse un bloc, les sons de pose et de porte.

## Simulation des blocs (`simulation/`)

- `Simulation::tick` tourne dans la boucle du monde, juste après l'heure. Ordre d'un tick : journal des
  joueurs, ticks de blocs, ticks de fluides, ticks aléatoires, puis diffusion. Les précipitations de
  vanilla passent avant les ticks aléatoires d'un chunk : leur place est dans `run_random_ticks`.
- `level.rs` donne `Level`, le seul accès au monde pendant ce tick :
  - `state`, `fluid`, `is_loaded` : lecture, air dans un chunk absent, `void_air` hors hauteur ;
  - `set_block(pos, état, drapeaux)` : écrit, planifie, prévient les voisins. `PLACE` (3) est la pose
    ordinaire, `CLIENTS` (2) ne prévient pas les voisins, `FIXED_SHAPES` (16) coupe les mises à jour
    de forme. Rend faux si rien n'a changé ;
  - `schedule_block(pos, bloc, délai, priorité)`, `schedule_fluid` : un seul tick en attente par case
    et par bloc, le premier gagne ; sauvés avec le chunk ;
  - `drop_loot`, `pop_item`, `level_event` : effets livrés après le tick ;
  - `rng` : le générateur du monde (48 bits de Java), `loot` : celui des tables de butin.
- `reactions.rs` est le point de branchement d'un bloc : `placed`, `neighbor_changed`, `reshaped` (rend
  le nouvel état, l'air détruit le bloc avec son butin), `block_tick`, `random_tick`. Ajouter un
  bloc = une branche dans la fonction voulue vers son module, comme `fluids.rs` et `bubbles.rs`.
- Les réactions sont dépilées dans l'ordre officiel : voisins ouest, est, bas, haut, nord, sud ;
  formes ouest, est, nord, sud, bas, haut ; ce qui naît d'une réaction passe avant la suivante.
  Profondeur de forme 512, un million de réactions en chaîne au plus.
- Une session n'écrit jamais par `Level` : elle passe par `write_tracked`, et les réactions
  tournent au tick suivant. `World::set_state` écrit sans réaction (outils, tests).
  `simulation::probe` prête un `Level` jetable pour une question en lecture (une plante tient-elle ici ?).
- Verrous : journal, puis registre ou cache ou colonne, puis ticks. Le journal reste tenu pendant tout
  le calcul : une session qui pose attend la fin du tick.
- Un chunk absent n'est jamais généré. Un chunk ne reçoit ses ticks planifiés que si ses huit voisins
  sont chargés et qu'un joueur est à portée (voir « Distance de vue ») ; ticks aléatoires, 3 par section
  (`PlayerRegistry::with_random_tick_speed(0)` les coupe : un test TCP qui compte des changements de
  blocs en a besoin, l'herbe sous un coffre finit en terre).
  Les comptes par section (`ticking.rs`) évitent de tirer dans une section sans bloc concerné.
- Une source posée par la génération ne coule qu'à la première mise à jour voisine, comme vanilla.
- Seaux : accroupi, l'eau va à côté d'un bloc qui pourrait la contenir. `buckets.rs` joue le son aux
  autres joueurs à 16 blocs, le client de l'auteur le joue lui-même. Un bloc gorgé cassé laisse son eau.
- Coût en release, 361 chunks chargés, un joueur : 0,1 à 0,2 ms par tick au repos (relief généré
  compris, sans aucun tick planifié), 0,4 ms en moyenne et 4 ms au pire quand un lac de 64 × 64 × 4
  s'ouvre sur 64 blocs avec neuf sources de lave.
- Eau, lave, blocs gorgés et colonnes de bulles : 144 arènes tirées au hasard, 24 instants chacune,
  identiques au serveur officiel (`tests-data/fluids.json`, `tools/oracle_fluids.py`).
- Feu (`fire.rs`) : `flame_at` donne l'état du feu pour une case, `holds` dit s'il y tient. Chaque
  pose d'un feu tire son délai (30 à 39 ticks) dans `rng`, l'ordre des tirages est celui de vanilla.
  Le changement d'âge n'est pas envoyé aux clients. Il faut un joueur non spectateur dans le rayon de la
  règle (128 blocs), distance mesurée depuis le coin de la case (hypothèse). Pas de portail du Nether.
- `conditions.rs` relève une fois par tick ce que la simulation lit dans le registre : joueurs,
  pluie, difficulté. `rains_at` demande un ciel ouvert depuis le début du tick : un toit retiré
  pendant le tick ne laisse passer la pluie qu'au suivant (`Level::unveiled`).
- Briquet et boule de feu (`ignition.rs`) : usure, son aux autres joueurs, bougies et feux de camp.
  Un feu retiré par un joueur donne l'événement 1009 à tous, auteur compris, au tick suivant.
- Blocs tombants (`falling.rs`, corps dans `bodies.rs`) : une entité par bloc, avancée après les ticks
  aléatoires si un joueur est à 8 chunks et si les chunks voisins sont chargés. Le mouvement est celui
  de `item_physics.rs` avec un autre gabarit (`Build`), identique au serveur officiel sur 70 cas
  (`tests-data/falling-bodies.json`, `tools/oracle_bodies.py`). L'eau et la lave ne poussent pas un
  bloc tombant ; elles poussent la TNT.
- La neige poudreuse porte à 0,9 de haut un corps tombé de plus de 2,5 blocs, et comme un bloc plein
  un bloc tombé de moins haut (`Body::fallen`).
- `Presence::upright` sert ces corps : lacet nul, donnée d'apparition, suivi à 160 blocs.
- Une stalactite frappe de `max(longueur, 6)` par bloc de chute, longueur 1 à 9 relevée sur le serveur.
- Explosions (`explosion.rs`) : `Blast { .. }.go_off(level, near)` choisit les cases, blesse, casse et
  allume dans l'ordre de tirage de vanilla. `near` vient de `conditions.targets` (joueurs, objets,
  orbes) et des corps. Les blocs passent par `Level`, donc un coffre rend son contenu. `Breaks::Worn`
  use le butin, `Breaks::Whole` le garde entier (TNT), `Breaks::Nothing` ne casse rien.
- `Effect::Shock` part après le tick : dégâts par `hurt`, puis `ControlMsg::Shock` envoie à chaque
  joueur à moins de 64 blocs le paquet d'explosion avec son propre recul.
- TNT (`tnt.rs`) : `tnt::prime` pose une entité à mèche de 80 ticks. Une session n'y touche pas : elle
  dépose un `Primer` dans `registry.primers`, lu au tick suivant. Prise dans une explosion : mèche de
  10 à 29 ticks, sans son ni objet. Brûlée : 80 ticks.
- Écarts : pas de redstone, de `unstable=true` ni de projectile en feu ; un seul générateur de butin au lieu
  d'un par table. Le recul d'un joueur ignore `explosion_knockback_resistance`.
- Coût en release : 1 à 2 ms pour une TNT, 11 ms au pire tick pour un tas de 64, 107 ms au pire (7 ms
  en moyenne) pour un tas de 1000, qui fait donc perdre quelques ticks.
- Manquent : la sauvegarde des corps en l'air et de la TNT allumée (perdus à l'arrêt), l'épaisseur des
  pointes après une casse, la téléportation de l'œuf de dragon.
- Manquent aussi : les supports (torche, rail sans appui) et les formes de clôture, de mur ou
  d'escalier après un changement voisin ; les précipitations.

### Lumière et ciel (`light.rs`, `sky.rs`)

- Aucune lumière n'est stockée : `level.lit(pos, lecture, seuil)` remonte de la case vers les sources
  par anneaux de coût et s'arrête dès que le seuil est atteint ou hors de portée. `Raw` compte le ciel
  plein, `Local` lui retire l'assombrissement du moment, `Block` ignore le ciel. Une colonne lue sert
  jusqu'au prochain changement de bloc du tick.
- `TickingSections` compte aussi par section les blocs qui éclairent et les blocs non vides : de nuit,
  sans source à portée, la réponse est immédiate ; une colonne se lit depuis sa dernière section pleine.
  Coût des ticks aléatoires sur le monde plat, un joueur, release : 0,3 ms de jour, 0,4 ms de nuit.
- `Sky::at(heure, météo)` donne l'assombrissement (0 à 11), la pluie et l'ouverture des fleurs.
  `rains_on(pos)`, `precipitation(pos)` et `biome(pos)` (zoom flou compris) sont publics dans `Level`.
- Écart : le calcul est immédiat, vanilla rend la lumière d'un bloc posé un tick plus tard.

### Pousse (`growth/`, `tending.rs`)

- `growth/mod.rs` range chaque état dans une famille (`Grower`) au démarrage ; `reactions.rs` n'a qu'un
  appel par fonction. Ajouter une plante = une variante et son module. `kinds.rs` compile les ensembles
  d'états écrits en étiquettes et noms de blocs.
- `tending.rs` est le côté session : houe, pelle, refus d'une graine qui ne tiendrait pas. Le son et
  l'usure partent après l'écriture du bloc. Ce qui tire au hasard dans le monde (piétinement) passe par
  la file `registry.chores`, vidée par la boucle après le journal des joueurs.
- `tests-data/growth.json` garde 454 relevés du serveur officiel : blocs autour, lumière, tirages forcés,
  blocs obtenus. `growth/vectors.rs` rejoue les familles écrites et compare la lumière de bloc des 454
  cas, celle du ciel des 110 cas relevés à lumière fraîche. `tools/growth_vectors.py` refait le fichier.
- Poudre d'os (`bonemeal.rs`) : `accepts` est la question posée par la session, `apply` agit au tick
  suivant et envoie l'événement 1505. `sea.rs` traite les plantes marines, `meadow.rs` l'herbe.
- Arbres et plaques : `features.rs` exécute les features du worldgen sur un `Level` (`LevelRegion`) et
  leur prête le générateur du monde, tirage pour tirage. Un arbre s'écrit sans réaction de forme, puis
  son contour réagit. Les 37 features se compilent au démarrage dans un fil à part (0,1 s en release).
- Feuilles (`leaves.rs`) : distance recalculée au tick planifié, chute à la distance 7. Une feuille posée
  à la main est persistante.
- `crimson_fungus` et `warped_fungus` tirent leur chance mais ne poussent pas : `huge_fungus` n'est pas
  écrit dans le worldgen. Manquent aussi les familles de la liste `UNTOLD` de `growth/vectors.rs`.

## Fenêtre d'inventaire et moteur de clic

Le module `menu.rs` modélise la fenêtre 0 (inventaire du joueur) et un moteur de clic pur et
déterministe. `container_click` et `container_close` sont des méthodes de `PlayerState` qui
transforment l'état et renvoient ce qui a changé ; le raccordement réseau vit dans `lib.rs`
(voir « Synchronisation de l'inventaire »), qui traduit ces sorties en paquets.

### Table des 46 cases

| cases | contenu | stockage |
|---|---|---|
| 0 | résultat de fabrication | `menu.result`, calculé, non inscriptible |
| 1 à 4 | grille 2x2 | `menu.crafting[case-1]` |
| 5 à 8 | tête, torse, jambes, pieds | `menu.armor[case-5]` |
| 9 à 35 | réserve | `inventory.slots[case]` |
| 36 à 44 | barre | `inventory.slots[case-36]` |
| 45 | main secondaire | `menu.offhand` |

Le curseur vit dans `menu.cursor`. Les 9 cases neuves (1 à 8 et 45) et le curseur naissent vides.
La barre et la réserve restent dans `Inventory.slots`, partagé avec `give`, la pose de blocs et la
consommation d'objets : `window_get`/`window_set` lisent et écrivent le même tableau, sans toucher
aux signatures ni au comportement de ces chemins existants.

### Sorties

- `ClickOutcome` porte `changed` (cases modifiées, triées croissant sans doublon), `cursor_changed`
  et `dropped` (piles à jeter au sol).
- `CloseOutcome` ajoute `returned` : les dépôts rangés dans l'inventaire, chacun `(index, pile)`
  avec un index d'`Inventory` (0 à 35 pour barre et réserve, 40 pour la main secondaire).
- Une pile ou un curseur à `count <= 0` est normalisé en vide avant de mesurer `changed`.

### Correspondance d'index

Un index d'`Inventory` devient une case de fenêtre pour le SWAP et les dépôts : `0..=8` vers la
barre `36..=44`, `9..=35` inchangé, `40` vers la main secondaire `45`.

### Marque de lancer déportée

Le moteur ne fait pas tomber d'objet lui-même : il remplit `dropped`, et l'appelant en fait des
entités (`throw_losses`).

### Cas qui produisent une pile à jeter

- Clic hors fenêtre `-999` : bouton gauche jette le curseur entier, bouton droit une unité.
- THROW (Q, Ctrl+Q) depuis une case pleine, curseur vide : une unité ou la pile entière.
- Débordement de SWAP : quand la cible ne peut pas tout accueillir, l'ancien contenu de la cible
  passe par le rangement d'inventaire et le reste non logé est jeté, en Survie, Aventure et
  Spectateur. En Créatif ce reste disparaît sans trace.
- Fermeture : le curseur puis les cases 1 à 4 sont rangés dans l'inventaire ; ce qui ne tient nulle
  part est jeté, tous modes confondus.

### Modes de jeu

Le débordement de SWAP, le CLONE et le glisser à la molette lisent le mode. Aventure et Spectateur
sont traités comme Survie. CLONE n'agit qu'en Créatif, curseur vide, et remplit le curseur d'une pile
pleine sans toucher la case. Le glisser à la molette n'agit lui aussi qu'en Créatif.

### Écart avec `give` et égalité d'objets

`give` range dans `Inventory.slots` et le moteur de clic jette son surplus via `dropped` : les deux
partagent le même stockage et les mêmes tailles de pile issues de `blocks.json`. Deux piles sont du même objet si leur identifiant et leurs
composants sont égaux (`ItemSlot::same_kind`). `ItemSlot::with_count` est la seule façon de scinder une
pile : elle garde les composants. Un objet entamé ne s'empile jamais, et `max_stack_size` ou
`equippable` portés par la pile l'emportent sur ceux de l'objet. `give`, le clic molette sur un bloc et
les seaux ne reconnaissent que les piles nues.

### Glisser et double-clic

Le QuickCraft est le glisser : le client envoie une suite de clics dont le bouton encode deux champs.
`header = button & 3` donne l'étape (0 début, 1 ajout de case, 2 fin) et `type = (button >> 2) & 3`
le mode de répartition (0 réparti, 1 une unité par case, 2 remplissage complet). Les codes client sont
donc 0, 1, 2 pour le bouton gauche, 4, 5, 6 pour le droit, 8, 9, 10 pour la molette.

L'état du glisser vit dans un champ privé de `MenuSlots` : actif ou non, type en cours, liste ordonnée
sans doublon des cases retenues. Il naît au repos, n'est jamais exposé ni persisté et n'est pas touché
à la fermeture de la fenêtre. Déroulé :

- Début (header 0) : valide seulement si aucun glisser n'est en cours. Le type 2 n'est accepté qu'en
  Créatif ; le type 3 ne l'est jamais. La case du clic est ignorée. Un type refusé remet au repos.
- Ajout (header 1) : la case rejoint l'ensemble si elle est dans `0..=45`, vide ou du même objet que le
  curseur, compatible avec l'emplacement, pas déjà présente, et que le curseur peut encore alimenter
  une case de plus (toujours vrai au type 2). Une case hors fenêtre est ignorée sans interrompre le
  glisser ; là où vanilla lèverait une exception, le moteur la laisse simplement de côté. Les bits de
  type du clic d'ajout ne sont pas relus.
- Fin (header 2) : répartition puis retour au repos dans tous les cas. Aucune case retenue ne fait
  rien ; une seule case délègue au clic simple selon le type (le type 2 n'y fait donc rien) ; deux cases
  ou plus reçoivent chacune la part du type (`curseur / n`, `1`, ou la capacité pleine), bornée par la
  capacité de l'emplacement, le curseur restant figé pendant la boucle avant de recevoir le reste. Une
  case devenue incompatible au recontrôle est sautée mais compte toujours dans `n`.

Tout autre clic reçu pendant qu'un glisser est actif l'annule et n'a aucun autre effet ; le clic
suivant agit normalement.

Le PickupAll est le double-clic : curseur plein, case du clic vide, il rassemble les piles du même
objet en deux passes selon le sens du bouton (`0..=45` au bouton gauche, à rebours sinon, tout autre
bouton comptant comme un sens inverse). La première passe ignore les piles déjà pleines, la seconde les
prend aussi, sans jamais dépasser la taille maximale. Le comportement est identique dans tous les modes.

## Synchronisation de l'inventaire

`lib.rs` raccorde les paquets 0x12 (Container Click) et 0x13 (Container Close) au moteur via les
fonctions pures `click_response` et `close_response`, puis émet les trames résultantes.

### Ordre des refus du clic (D5)

`click_response` filtre avant toute mutation et avant d'appeler `container_click` :

1. `container_id != 0` : réponse vide, aucun state tiré, inventaire et compteur intacts.
2. Spectateur : un seul `container_set_content` de la fenêtre lu en lecture seule, un state tiré, le
   moteur n'est pas appelé (l'inventaire ne bouge pas).
3. `slot >= 46` : réponse vide, aucun state tiré.
4. Sinon le clic est appliqué, y compris une case négative comme `-999` ou `-5`, que le moteur gère
   lui-même. La concordance du state est mémorisée avant l'appel mais n'empêche jamais l'application.

### Trames correctrices (D6)

Aucune vue distante de l'inventaire n'est gardée : tout changement hors clic (give, pick, seau, pose,
case créative) est déjà émis par son propre chemin ou prédit par le client, donc une correction ne
part que là où la prédiction du client diverge de l'état serveur. Quand le state du clic ne concorde
pas, un unique `container_set_content` post-clic resynchronise toute la fenêtre. Quand il concorde,
seules les cases dont la pile prédite ne correspond pas à l'état obtenu reçoivent un `container_set_slot`,
et le curseur un `set_cursor_item` si le curseur prédit diffère. Le client n'envoie que des empreintes
de composants : une pile à composants ne concorde donc jamais et repart toujours dans une trame. Les cases hors `0..=45` annoncées par
le client sont ignorées.
La case 0 suit ses propres trames (voir « Case résultat ») et n'est comparée que si le client l'annonce.

### Identifiant de state (D3, D4)

Chaque émission de fenêtre 0 tire `next_container_state_id`, un compteur par joueur masqué par
`& 0x7FFF` : il repart donc à 0 après 32767. À la connexion (D4), un `container_set_content` de 46
cases vides et d'un curseur vide part en state 1, juste après la météo et avant les chunks ; le
premier `give` tire donc le state 2.

### Fermeture (D8)

`close_response` émet, dans l'ordre : `set_player_inventory` pour chaque dépôt rangé (curseur puis
cases 1 à 4), un `container_set_slot` vide pour chaque case de `0..=4` vidée, puis `set_cursor_item`
vide si le curseur a changé. Écart assumé avec vanilla : aucun `container_set_slot` redondant n'est
envoyé pour les cases 9 à 45, déjà couvertes par les `set_player_inventory`.

### Raccourcis clavier et case créative (D2 à D5, D9)

Le paquet 0x29 (Player Action) porte aussi trois raccourcis d'inventaire, interceptés avant
`handle_player_action` sans lire position, face ni séquence (une séquence négative ne déconnecte donc
pas sur ces actions) :

1. Action 4 (Ctrl+Q) jette toute la pile sélectionnée, action 5 (Q) en jette une unité. La case
   sélectionnée est vidée d'autant, aucune trame ne part : le client prédit déjà le retrait, seule la
   perte est journalisée. Case vide ou mode spectateur : rien.
2. Action 7 échange la case sélectionnée (`36 + case active`) et la main secondaire (case 45). Si les
   deux contenus sont égaux (deux vides ou deux piles identiques), rien ne part et le compteur ne
   bouge pas. Sinon l'échange produit deux `container_set_slot` ordonnés, case sélectionnée puis case
   45, chacun à un state consécutif tiré de `next_container_state_id`. Jamais de perte.

Le paquet 0x39 (Set Creative Mode Slot) passe par la même logique que les raccourcis. Hors créatif il
est ignoré. En créatif une pile est valide si elle est vide ou si sa quantité tient dans la taille
maximale de l'objet (objet inconnu : taille 0, donc refusée ; une quantité nulle ou négative arrive
déjà comme pile vide au décodage). Une case `1..=45` valide est écrite sans contrôle de type ni de
taille (9 à 44 par la réserve, 1 à 8 et 45 par la fenêtre), sans trame ni state. Une case négative
avec une pile valide non vide jette cette pile (perte journalisée), l'inventaire restant intact. La
case 0, les cases `>= 46` et les piles invalides ne font rien.

Ces trois chemins sont muets côté client parce qu'il les prédit lui-même (D9). Un clic correctement
prédit au state courant qui suit un raccourci ne produit donc aucune trame et ne touche ni le curseur
ni un glisser en cours ; l'échange de main secondaire est déjà corrigé par ses deux
`container_set_slot`.

### Objets jetés

Toute pile de `dropped` (THROW, clic `-999`, débordement de SWAP en Survie, surplus à la fermeture),
tout jet clavier Q et Ctrl+Q et tout jet d'une case créative négative deviennent une entité objet
lancée depuis les yeux du joueur. Les jets créatifs sont limités à 1 480 points, 20 par jet, un point
rendu par tick, comme sur vanilla.

### Écarts assumés

Comme pour le moteur (D14), la pose de blocs en Survie consomme l'objet sans émettre de
`container_set_slot` (le client prédit déjà la décrémentation). Les raccourcis de jet n'animent pas le
bras. Une case créative portant un objet inconnu ou un composant mal formé coupe la connexion, comme
vanilla. Poser un bloc ne reporte pas encore les composants de l'objet (nom, contenu) sur la block entity.

## Conteneurs (D5, D11, D12)

Les coffres, coffres piégés et tonneaux portent une block entity de 27 cases. `write_tracked` capte le
vecteur de piles rendu par `World::set_state` : un changement d'état du même bloc garde la block entity
et son contenu, la disparition du bloc la retire en rendant ses piles non vides par case croissante.
`ActionResult::Respond` transporte ce vecteur `lost` ; la casse (`handle_player_action`) et la complétion
de portail (`portal::try_complete`) le remplissent, la pose et les seaux le laissent vide (D12).

### Pertes journalisées

`emit_interaction` journalise chaque pile de `lost` par `log_inventory_loss` avec la cause
`Cause::ConteneurDetruit`, pour la casse comme pour la pose d'œil complétant un portail. Aucune entité
objet, aucun paquet supplémentaire : le `block_update` déjà diffusé suffit (D11/D13). Une destruction
refusée (hors portée, spectateur, action ignorée) ne modifie rien et ne journalise rien.

### Piles acceptées

`BlockEntity::set_slot` refuse, sans rien changer, une pile que la relecture du fichier rejetterait
(objet inconnu, quantité supérieure à 99) : un seul emplacement invalide ferait rejeter tout le chunk.

## Menus de blocs

Un conteneur nommé s'ouvre sous son nom. Le composant `lock` suit le bloc mais n'empêche pas l'ouverture.
Un clic droit sur un coffre, un coffre piégé, un tonneau, un établi ou un fourneau ouvre son écran (`container_menu.rs`),
sauf accroupi avec un objet dans une main. Un spectateur peut ouvrir et regarder, jamais modifier.
Devant un coffre au butin pas encore tiré, il reçoit `container.spectatorCantOpen` dans la barre d'action et
la table reste ; le numéro de fenêtre avance quand même, comme dans vanilla.

- Le moteur de clic de `menu.rs` est commun à toutes les fenêtres : `Place::of(kind, slot)` traduit un
  numéro de case en emplacement réel. La fenêtre 0 garde ses propres accès (`window_slot`), utilisés par
  les raccourcis et la case créative même quand un autre écran est ouvert.
- Le contenu d'un conteneur vit dans le monde. Un clic passe par `World::with_container` : lecture,
  clic et écriture sous le verrou de la colonne, donc deux joueurs ne peuvent pas prendre la même pile.
- `known` retient ce que le client croit voir dans le conteneur. Toutes les 50 ms, `sync` envoie les
  seules cases qui diffèrent, ce qui propage les gestes des autres joueurs.
- `sync` ferme l'écran quand le bloc a changé ou quand l'œil est à plus de 4 blocs au-delà de la portée.
  Entre-temps, les clics sont ignorés.
- Chaque fenêtre a son compteur de state ; les identifiants de fenêtre tournent de 1 à 100.
- Un objet reçu (`/give`, ramassage) pendant qu'un écran est ouvert part dans les cases et le state de cet
  écran (`inventory_frame`). Une case qu'il ne montre pas (armure, main secondaire) attend la fermeture.
- À la fermeture, le curseur et la grille de l'établi reviennent à l'inventaire, le surplus est journalisé.

Écarts assumés : un coffre s'ouvre même sous un bloc plein, et ni le couvercle, ni l'état ouvert du tonneau, ni les sons ne sont émis.

## Fourneaux (`furnaces.rs`)

- La boucle à 20 ticks par seconde fait cuire les fourneaux jusqu'à un chunk au-delà de la distance de
  simulation d'un joueur (relevé sur le jar). Plus loin ou sans joueur, ils s'arrêtent, sans rattrapage au retour.
- Un changement de l'état `lit` part en `block_update` à tous ceux qui ont le chunk.
- Un fourneau cassé rend son contenu comme un coffre. L'expérience due part au tick suivant, au centre du
  bloc, par `release_experience` : partie entière de compteur × expérience, plus un point avec la
  probabilité du reste, recette par recette. Chaque recette lâche ses propres orbes.
- L'écran suit les quatre valeurs de cuisson (`container_set_data`) : toutes à l'ouverture et après un
  contenu complet, puis les seules valeurs changées, après les cases, à chaque tick et après chaque clic.
- La case combustible prend aussi un seau vide, un seul. La case de sortie refuse tout dépôt, mais se vide
  dans un curseur du même objet si tout y tient. Shift-clic : entrée d'abord, sinon combustible, sinon
  sac ou barre, sans repli quand la case visée est prise.
- Un clic qui retire quelque chose de la sortie, même une partie, rend `MenuResponse.cooked` : l'expérience
  part à la position du joueur, avant les trames de cases, et les compteurs repartent de zéro.
- `tests/data/fourneaux-26.3.txt` rejoue deux séances capturées sur un serveur officiel, ticks compris,
  octet pour octet. Écart connu, `/give` ne complète pas la pile de la main secondaire.

## Case résultat (`craft_menu.rs`)

- Le résultat est recalculé à chaque écriture dans la grille 2x2 ou 3x3 : `menu_set` déclenche le calcul,
  `menu_set_silently` non. Vanilla ne recalcule pas quand un shift-clic grossit une pile ou n'en déplace
  qu'une partie. `menu_take` écrit deux fois quand il vide la case, d'où deux trames, comme vanilla.
- Chaque calcul pousse une trame de case 0 (`ClickOutcome.results`), même vide ou inchangée, avant les
  corrections du clic. Prendre un établi montre donc une plaque de pression puis un bouton pendant une
  fraction de seconde : c'est le comportement vanilla.
- La prise est tout ou rien, bouton gauche ou droit. Elle retire une unité par case, ligne par ligne, puis
  pose le reste (seau, flacon) : dans la case si elle est vide, sinon dans l'inventaire, sinon au sol.
- Shift-clic : le résultat est rangé à rebours (44 vers 9, ou 45 vers 10 à l'établi), puis on fabrique, et
  on recommence tant que le même résultat revient. Ce qui ne rentre pas au dernier tour tombe au sol, et
  un inventaire plein arrête tout sans rien consommer. Un shift-clic peut donc émettre 64 trames de case 0.
- Touche 1 à 9 ou F sur le résultat : seulement vers une place vide. Q jette une fabrication, Ctrl+Q toutes.
- Une case créative écrite dans la grille met aussi le résultat à jour, par une trame de case 0.
- `CraftResult.recipe` retient l'identifiant de la recette montrée : la prise la débloque dans le livre.
- `tests/composants.rs` rejoue des séquences capturées sur un serveur officiel
  (`tests/data/fabrication-26.3.txt`, clics et réponses octet pour octet).

## Livre de recettes (`recipe_book.rs`)

- `PlayerState::book` tient les recettes connues, celles en surbrillance et les huit réglages, par indice
  de `recipe_book()`. À l'entrée en jeu partent `update_recipes`, puis `recipe_book_settings` et
  `recipe_book_add` avec remplacement ; un joueur nouveau reçoit un livre vide.
- `recipe_book_seen_recipe` retire la surbrillance, `recipe_book_change_settings` mémorise. Rien ne répond.
- Déblocages : objet présent dans les 36 cases, l'armure ou la main secondaire, dix cases occupées pour le
  coffre, premier tick pour l'établi (sans notification), bloc `water` dans la boîte du joueur pour les
  bateaux, recette utilisée à la prise d'un résultat. `PlayerBook.held` évite de réévaluer un inventaire
  inchangé ; le curseur et la grille ne comptent pas.
- `book_news` rend les paquets en attente. Il est appelé avant les trames de cases (don, ramassage, clic),
  `tick_book` rattrape tout le reste à chaque tick. Un paquet par recette, dans l'ordre alphabétique (vanilla :
  ordre de hachage), sauf la prise dans un fourneau : un seul paquet, après l'expérience.
- Une recette sans affichage (`firework_rocket`, réparation) n'entre jamais dans le livre. Une recette
  inconnue du livre se fabrique quand même.

## Remplissage par le livre (`place_recipe.rs`)

- `container_menu::place` vérifie la demande en silence : fenêtre ouverte et à portée, pas de spectateur,
  recette connue, faite pour ce menu et tenant dans sa grille. `Plan` donne les cases à remplir et à vider.
- Le stock compte la grille d'abord, puis les 36 cases, sans les piles usées, enchantées ou nommées. Chaque
  ingrédient reçoit un seul type d'objet : `Stock::assign` déplace les choix déjà faits s'il le faut. Vanilla
  prend un ordre de hachage, ici l'objet déjà en grille passe devant.
- À l'établi, la case 0 part une seule fois, calculée avec la recette demandée comme indice, même si rien ne
  bouge. Dans la grille 2x2, une trame de case 0 par case vidée puis par case remplie (déduit, pas capturé).
- Ordre des trames : case 0, fantôme, cases changées, données du fourneau. Comme vanilla en survie, la
  demande est abandonnée si la grille ne peut pas revenir dans l'inventaire ; en créatif, le reste demeure.
- Au fourneau, la sortie retourne aussi dans l'inventaire. L'expérience due reste dans le bloc.

## Objets au sol

- `item_physics.rs` est pur : un pas de simulation à partir d'une fonction qui donne l'état d'un bloc.
  `item_entity.rs` tient les entités, leurs spectateurs, la synchronisation et le ramassage.
- La trajectoire est identique au bit près à celle du serveur officiel sur 51 cas mesurés
  (`tests-data/item-physics.json`) : sols, dalles, escaliers, barrières, glaces, slime, lit, sable des
  âmes, miel, toile, neige poudreuse, eau et lave calmes. Le client rejoue les mêmes calculs, donc
  aucune correction visible. Le frottement est calculé en f32 puis appliqué en f64 : passer tout en
  f64 suffit à dériver.
- Rebond : `(|v| + f × 0,04) × (1 − 0,02 × f) × e`, `f` étant la part du trajet parcourue avant l'impact,
  `e` valant 0,8 sur le slime et 0,6 sur un lit. Pas de rebond sous 0,04 de vitesse.
- Toutes les boucles à 50 ms passent par `TickClock` : un tick en retard est rattrapé aussitôt, un gel de
  plus de 2 s est abandonné, comme vanilla. En mode `Delay`, Windows allonge chaque tick à environ 68 ms
  (14,6 ticks par seconde au lieu de 20) et tout ce qui bouge ralentit face au client.
- La simulation part de la vitesse déjà quantifiée pour le réseau, celle que le client a reçue.
- Une entité n'avance et ne vieillit que si un joueur a son chunk. Elle disparaît à 6 000 ticks.
- Un conteneur cassé éclate chaque pile en paquets de 10 à 30, tous au même point, ramassables tout de
  suite : mesuré sur le serveur officiel.
- Les composants suivent la pile du jet au ramassage. Deux piles ne fusionnent, au sol ou en main, que si
  leurs composants sont égaux.
- Le ramassage se fait dans la session du joueur, sous le verrou des entités : deux joueurs ne peuvent
  pas prendre la même unité. Un objet n'est ramassable qu'un tick après avoir été montré.
- La session écrit directement ce qu'elle ramasse, alors que l'apparition de l'entité passe par sa file
  sortante. `deliver_queued` vide donc la file avant chaque ramassage, objets et orbes : sinon, sous
  charge, la prise part avant l'apparition et l'entité reste affichée chez le client.
- Courant (`current.rs`) : poussée au début et à la fin de chaque tick, colonnes de bulles au contact.
  Usure (`item_hazards.rs`) : 5 points de santé ; lave 4 par case touchée, feu 1, feu des âmes 2,
  cactus 1, brûlure 1 toutes les 20 unités du compteur de feu ; la netherite ne craint que le cactus.
  Le contact suit le trajet du tick, axe par axe. Position, vitesse, feu et santé sont identiques au
  serveur officiel sur 57 cas (`tests-data/item-current.json`, `tools/oracle_currents.py`).
- Manquent : la flamme visible d'un objet qui brûle, le son de l'objet détruit, la sauvegarde des
  entités (perdues à l'arrêt du serveur).

## Minage

### Vitesse (`mining.rs`)

- `destroy_progress` rend la part du bloc cassée par tick : `vitesse / dureté / diviseur`, diviseur 30
  avec le bon outil, 100 sinon. Une vitesse au-dessus de 1 reçoit d'abord `mining_efficiency`, puis elle
  est multipliée par `submerged_mining_speed` (0,2 au départ) si l'œil est dans l'eau et divisée par 5 en
  l'air. Calcul en `f32`, dans l'ordre des opérations de vanilla.
- Dureté 0 donne l'infini (casse au premier tick), dureté négative donne 0 (jamais cassé).
- La vitesse et le droit au butin viennent des règles du composant `tool`, lues séparément : la première
  règle qui porte une vitesse, puis la première qui porte `correct_for_drops`.
- Le test `every_tool_agrees_with_the_vanilla_oracle` compare les 38 outils et la main nue aux
  35 723 états du jar.
- `Gear` (`mining_gear.rs`) réunit l'outil et les deux attributs, tirés d'Efficacité (main) et d'Affinité
  aquatique (casque) avec les valeurs de `mining_enchantments.json`. Le test
  `enchanted_gear_agrees_with_the_vanilla_oracle` compare 160 combinaisons aux 35 723 états du jar.
- Le client calcule lui-même sa casse : `mining_gear::show` lui envoie `update_attributes` au tick qui suit
  un changement, sinon Efficacité ne se verrait pas. `shown_boosts` retient ce qu'il connaît et se vide à
  la réapparition. Les autres joueurs ne reçoivent pas ces deux attributs, sans effet chez eux.
- Célérité, Fatigue et l'attribut `block_break_speed` sont absents : valeurs par défaut.

### Butin des blocs (`loot.rs`)

- `block_loot()` compile les tables de `loot_tables.json` au démarrage. Un type d'entrée, de condition,
  de fonction ou de nombre non géré, ou un champ inattendu, arrête le serveur en nommant la table et le
  type. Seules les formes présentes dans les tables de blocs et de coffres de la 26.3 sont écrites.
- `block_drops(tables, état, outil, above, composants, rng)` rend les piles lâchées. Il rend une liste vide
  avec le mauvais outil. `above(dy)` donne l'état du bloc `dy` cases plus haut, lu AVANT la suppression :
  l'herbe haute vérifie que son autre moitié est là.
- Le jumeau (porte, lit, plante double) est évalué à part, sans outil et avec de l'air autour : la table
  d'une porte ne donne l'objet que pour la moitié basse, donc casser le haut doit aussi lire le bas.
- Toucher de soie et Fortune sont lus sur l'outil (`Tool`) : `table_bonus` prend la chance du niveau, ou la
  dernière au-delà ; `apply_bonus` multiplie un minerai par `max(1, tirage de 0 à niveau + 1)` (aucun tirage
  au niveau 0), ajoute de 0 à `bonusMultiplier × niveau`, ou ajoute des essais. Un autre enchantement dans
  une table arrête le serveur.
- `blast_drops(tables, état, usure, above, composants, rng)` sert aux explosions, sans contrôle d'outil :
  `survives_explosion` et `explosion_decay` y tirent une chance de 1 / puissance si l'usure est donnée.
- Le hasard vient du `Xoroshiro` de vanilla, consommé dans le même ordre. Le test
  `every_block_matches_the_vanilla_oracle` retrouve exactement les totaux de 500 tirages du jar pour tous
  les états, à main nue, aux cisailles et à la pioche en fer (herbe haute et grande fougère exclues : leur
  table lit le monde). `enchanted_tools_match_the_vanilla_oracle` fait de même à la pioche en fer avec
  Toucher de soie, Fortune 1, 2, 3 et 7, puis les deux ensemble.
- `copy_components` recopie sur l'objet les composants du bloc (`BlockEntity::components`, lu avant la
  suppression), `copy_state` les propriétés d'état quand l'une diffère du défaut, `dynamic` les tessons d'un
  pot fêlé. Des piles d'un même objet ne se cumulent que si leurs composants sont égaux.
- En créatif, seules une boîte de Shulker non vide et une ruche avec des abeilles ou du miel tombent, avec
  tous leurs composants et au centre exact du bloc (`BlockEntity::creative_item`).
- `carrier_tests.rs` rejoue les 368 cas de `tests-data/oracle-porteurs/porteurs.tsv` (95 blocs) : état posé,
  étiquette envoyée au client, butin à la main et au toucher de soie, butin en créatif, contenu répandu.

### Butin des coffres (`chest_loot.rs`, `loot_items.rs`)

- Même moteur que les blocs : `loot.rs` y gagne les entrées pondérées, les tables imbriquées (8 niveaux au
  plus) et la condition de biome ; `loot_items.rs` porte les fonctions propres aux coffres (enchantements,
  usure, potion, corne, ragoût, nom). Le trait `Draw` laisse le même code tirer sur `Xoroshiro` (blocs) ou
  sur le générateur historique (`Lcg`, coffres).
- Tirage d'un coffre : graine de la table, ou graine d'horloge si elle vaut 0 ; tirage des piles ; mélange
  des cases vides ; division des piles de plus de 1 tant qu'il reste des cases ; mélange ; les cases se
  prennent par la fin. Une entrée seule candidate ne consomme aucun tirage de poids.
- Un composant égal à la valeur par défaut de l'objet est retiré, et `set_damage` ne tire rien si l'objet
  ne s'use pas : sans cela, tout ce qui suit est décalé.
- `every_chest_matches_the_vanilla_oracle` compare cases, quantités et composants aux coffres remplis par le
  jar (`tests-data/oracle-coffres/coffres.json`, 58 tables). `tools/oracle_chests.py` refait le fichier avec
  d'autres graines ou en plus grand : 14 172 coffres sans écart.
- `exploration_map` rend la carte telle quelle, comme vanilla quand aucune structure n'est trouvée.
- Une table inconnue journalise une erreur et laisse le coffre vide.

### Casse progressive (`digging.rs`)

- Survie : START note la position et le tick, STOP casse si `vitesse par tick × (ticks écoulés + 1)`
  atteint 0,7. Sinon le bloc reste et le serveur le casse seul quand le compte atteint 1. Sans STOP, rien
  ne casse. ABORT annule, quelle que soit la position reçue. CHANGE_DESTROY_DIRECTION ne change rien.
- Une seule casse par joueur : un second START renvoie l'ancien bloc au casseur et repart de zéro.
- Portée mesurée de l'œil à la face la plus proche : 4,5 + 1 en survie, 5 + 1 en créatif. Hors portée, seul
  l'accusé part.
- Créatif : cassé au START, sauf avec une épée, un trident ou une masse (bloc renvoyé intact). Aventure et
  spectateur : accusé seul. Dureté négative : STOP renvoie le bloc intact.
- Le temps vient de l'horloge murale (50 ms par tick), pas de `current_tick` : un serveur en retard de
  quelques ticks refuserait la casse d'un client normal.
- `block_destruction` part à chaque changement d'étape vers les autres joueurs à moins de 32 blocs, puis −1
  à la fin. L'étape 10 (temps écoulé, STOP attendu) efface les fissures chez le client. `Slot.digging`
  garde la casse en cours pour que `PlayGuard` l'efface à la déconnexion.
- `Digging::abandon` termine la casse : appelé au changement de mode et à la mort.
- `PlayerState::mine` est le seul endroit qui retire un bloc miné en survie. Le butin y est lu avant la
  suppression, tant que le bloc et son jumeau sont là. L'expérience et l'usure s'y branchent.
  Le compte des blocs minés (`take_mined`) nourrit l'épuisement au tick de survie suivant.
- `publish` envoie les fissures puis pose le butin au sol par `ItemEntities::drop_from_block` : centre du
  bloc ±0,25, 0,125 plus bas, vitesse (±0,1 ; 0,2 ; ±0,1), ramassable après 10 ticks. Le contenu d'un
  conteneur reste éparpillé à part, par `scatter`.
- La casse finie par le serveur envoie `BLOCK_UPDATE` au casseur : l'accusé du STOP lui avait rendu le bloc.
- Écarts voulus avec le jar 26.3, observés en pilotant `ServerPlayerGameMode` : il compte la casse retardée
  depuis la connexion du joueur (un START suivi d'un STOP suffit alors à casser la pierre à la main au
  tick suivant), et un STOP après ABORT peut encore casser. Il renvoie aussi le bloc sur un START en
  aventure ou en spectateur, et rien sur un STOP de bedrock.

## Usure et enchantements (`wear.rs`, `enchants.rs`, `dice.rs`)

- `wear(case, points, dé)` est le seul endroit qui use un objet : arme, armure, bouclier ou outil.
  L'appelant donne les points (`damage_per_block` pour un bloc cassé, `item_damage_per_attack` pour un
  coup) et n'appelle pas en créatif. `Broken` : la case est vidée, il reste à envoyer l'`entity_event`.
- Solidité tire un flottant par point, aucun sans l'enchantement : `n / (n + 1)` d'épargner le point,
  `2n / (5n + 5)` pour les objets du tag `enchantable/armor`.
- `Enchants::of(pile).level(Enchant::Efficiency)` lit un niveau sans passer par le combat. Un enchantement
  absent de `NAMES` est ignoré, une valeur illisible donne une pile sans enchantement.
- Minage (`tool_wear.rs`) : `mine` note les points dus (`cost_of_breaking`, nul pour un bloc de dureté 0,
  jamais en créatif), `settle` use la main après le butin et l'expérience et avant tout envoi, `show`
  envoie `entity_event` 47, puis l'équipement et la case : le client dessine les éclats de l'objet
  encore en main.
- `Dice` sépare les règles de leur hasard : `Luck` sur la graine de la session, une suite écrite d'avance
  dans les tests.

## Attributs et armure (`attributes.rs`, `fighter.rs`, `guard.rs`)

- `Fighter` garde ce que le combat retient d'un joueur. `fighter::tick` compare l'équipement à celui du
  tick précédent, pose et retire les modificateurs, puis envoie `update_attributes` pour les seuls
  attributs touchés. Un objet pris en main dans le tick frappe donc encore avec les attributs de l'ancien.
- Le registre garde la dernière liste d'attributs et les quatre pièces d'armure de chaque joueur : un
  témoin qui arrive les reçoit dans le lot d'apparition. `attack_damage`, `attack_knockback` et
  `knockback_resistance` ne partent jamais, le client vanilla non plus ne les reçoit pas.
- `Vitals::suffer` et `advance` passent par un `Guard` : résistance au feu, casque sous une enclume, usure
  puis armure, effet Résistance, protections, dans cet ordre. `Gear` est celui du joueur.
- Une pièce qui casse perd ses modificateurs avant le calcul de l'armure et ne protège pas du coup.
  L'usure se calcule sur les dégâts avant armure.
- `Fighter.effects` est l'accroche du lot effets : niveau de Résistance et résistance au feu, à zéro ici.
- `mark_worn` note une case usée par le serveur : renvoyée au tick suivant, sans son d'équipement.

## Corps à corps (`melee.rs`, `strike.rs`, `assault.rs`, `knockback.rs`, `motion.rs`)

- L'attaquant valide (cible connue, portée depuis sa propre position, type de cible) et calcule le
  coup avec `Attack::stroke`. La tâche de la victime le reçoit par `PlayerRegistry::assault`,
  applique tout, envoie ses paquets, puis répond par `ControlMsg::Outcome`. Sons, balayage, usure de
  l'arme et particules partent à la réponse : l'ordre vu par les témoins est celui de vanilla.
- En attendant la réponse, l'attaquant ne lit plus ses paquets, 5 ticks au plus. Un `Assault` détruit
  sans réponse répond « refusé » : aucune attente sans fin.
- Un joueur frappé garde côté serveur sa vitesse d'avant le coup ; le recul n'existe que chez son
  client. Un coup partiel, un balayage et les épines, eux, changent la vitesse du serveur.
- `Motion` rejoue la vitesse que vanilla garde pour un joueur (gravité, frottement, saut) : elle entre
  dans le calcul du recul. Le saut fait partie de ce qui est montré aux témoins.
- Les coups de `tests-data/coups.json` passent par `Attack::stroke`, `receive` et `wear`, au bit près.
- `Target` (`target.rs`) décrit ce qui se frappe, joueur ou créature (`Prey`). `deliver` envoie le coup à la
  tâche du joueur, ou l'applique aussitôt à la créature (`Creatures::assault`) ; les deux répondent par le
  même `Outcome`, donc la suite (balayage, masse, usure, épuisement, sons) n'est écrite qu'une fois.
- La règle `pvp` ne protège que les joueurs.
- Écarts : deux positions sans `client_tick_end` ne déconnectent pas ; la vitesse d'un joueur blessé
  par son environnement n'est pas envoyée.

### Bouclier (`brandish.rs`, `Gear::block`)

- `Raised` est l'objet levé (main, type, ticks). Il occupe la même place qu'un repas : un seul usage à la
  fois, arrêté par le relâchement, le changement d'objet ou la mort. Le blocage commence au 5e tick.
- Un coup bloqué arme quand même l'invulnérabilité, avec un dernier coup de 0. L'attaquant reçoit un
  refus : ni usure de l'arme, ni recul, ni effet d'enchantement.
- Une hache pose 100 ticks de recharge (`Cooldowns`, par type d'objet) : le groupe du composant
  `use_cooldown` n'est pas lu.

### Masse (`smash.rs`)

- Un coup de masse après plus de 1,5 bloc de chute remet la chute de l'attaquant à zéro, le relance à
  peine vers le haut et pousse les vivants à moins de 3,5 blocs de la cible (`ControlMsg::Shove`).
  Chaque voisin calcule sa poussée depuis sa propre position et sa résistance au recul.
- Écart : Bourrasque n'a aucun effet.

### Lances (`spear.rs`)

- L'estoc arrive par `player_action` 8, la charge par l'usage de l'objet (`Raised`). Les deux passent
  par un `Lunge` : une file de cibles frappées l'une après l'autre, la suivante partant à la réponse
  de la précédente, ce qui garde l'ordre des paquets de vanilla.
- Les cibles sont les vivants dont la boîte coupe le segment du regard, arrêté par le premier bloc à
  collision (`ray.rs`). À défaut, la boîte élargie de 0,125 compte aussi, si le segment y entre par
  l'extérieur et si, de ce point, un rayon vers le milieu de la cible atteint sa vraie boîte avant un mur
  (`Ray::pierces`, retrouvé sur 24 000 visées du jeu, 2 000 versionnées). Le mouvement connu de l'attaquant
  l'allonge ; plus de 10 blocs en un paquet compte pour zéro, sinon un client falsifié choisirait sa portée
  et ses dégâts.
- La victime est poussée même si elle refuse les dégâts (`Manner::Thrust`). `Slot::drift` porte le
  mouvement connu de chaque joueur, pour la vitesse relative de la charge.
- Une cible poussée freine l'attaquant une fois, deux fois avec Recul (`Jab::recoil`).
- Une cible touchée par la charge reste intouchable 10 ticks, même si le contact était trop lent pour la
  blesser (`spear-charges.json`, 93 contacts dont 37 trop lents, `tools/SenseProbe.java` avec `charge 2000`).
- `gaze` prend le lacet opposé avant la table des sinus : le jeu fait de même, et l'arrondi vers zéro de
  l'indice donne une autre case pour un angle négatif.
- Hypothèse : une charge coûte à l'attaquant le même épuisement qu'un estoc.

### Suivi de combat (`feud.rs`)

- `Feud` garde les blessures d'un joueur, son combat en cours et le dernier joueur qui l'a frappé.
  `survival::show_blow` les note, `death::die` en tire l'`Epitaph`, donc la clé et le tueur.
- Le calme (100 ticks, 300 en combat) n'est vérifié que tous les 20 ticks, comme vanilla : une fin de
  combat tombe entre 301 et 320 ticks après le dernier coup. Le crédit de mort tient 100 ticks.
- Une chute mortelle est racontée depuis la plus longue chute du suivi, et par la blessure d'avant.
- L'arme n'est montrée que si elle porte un nom. `Component::from_nbt` relit ce nom et n'en garde que
  ce qu'un client sait lire : le message part à tout le monde, un nom falsifié les déconnecterait.
- Écart : l'infobulle de l'arme ne montre que son nom, ses enchantements, son usure et son éclat.

## Vie, faim et dégâts

- `vitals.rs` est le modèle pur (aucune entrée-sortie) : jauges, filtre et recharge
  des coups. `survival.rs` fait avancer ce modèle et traduit ses événements en
  paquets. Sans configuration un joueur arrive en survie ; `VERDIGRIS_GAMEMODE` ou
  `PlayerRegistry::with_gamemode` imposent un autre mode.
- Horloge : `survival::tick` avance d'un tick à chaque battement du `TickClock` de la
  tâche joueur, qui rattrape les retards.
- Un seul chemin pour les dégâts : `Vitals::hurt(source, montant, règles)` décide,
  `survival::show_blow` diffuse. Le vide passe par là comme tout le reste.
- Ordre dans un tick : `damage_event`, puis `set_health`, puis `set_entity_data`.
- Un coup reçu pendant la recharge mais plus fort n'envoie ni animation ni son ; il
  peut tout de même tuer.
- L'état vit dans `PlayerState::survival`. `condition.rs` est son seul passage vers le
  fichier joueur : vie, faim, saturation, épuisement, air, feu, distance de chute, temps
  depuis la mort et lieu de la dernière mort. Types relevés dans un fichier du serveur
  officiel (`Air`, `Fire` et `DeathTime` en Short, `fall_distance` en Double). Une valeur
  hors bornes est ramenée dedans, un champ illisible reprend sa valeur saine.
- Un joueur qui se déconnecte mort revient mort, comme sur le serveur officiel : santé à 0,
  pas de second `player_combat_kill`, disparition dès que les 20 ticks sont passés, puis
  réapparition à la demande. `PlayerRegistry::publish_vitals` est appelé avant `activate`,
  sinon le mort ramasserait son butin au premier tick.
- Immunité tant que le client n'a pas envoyé `player_loaded`, 60 ticks au plus.
  Écart : à la connexion les paquets du joueur restent acceptés pendant ce délai.
- Faim : `Vitals::digest` suit l'ordre vanilla (épuisement au-delà de 4, puis une
  seule branche parmi régénération rapide, lente et famine), en `f32`. La suite
  captée depuis 9 PV est comparée au bit près dans les tests.
- L'épuisement d'une action (sprint, saut, casse, coup reçu) épargne créatif et
  spectateur ; celui de la régénération s'applique à tous, comme dans `digest`.
- Sprint : 240 blocs parcourus un par un donnent un peu moins de 24 d'épuisement en
  `f32`, donc le premier point de faim tombe au 241e.
- En peaceful la régénération paisible (1 PV par seconde) s'ajoute à la régénération
  rapide quand la faim est pleine et la saturation non nulle.
- Mort (`death.rs`) : écran de mort, message à tous, inventaire jeté puis vidé case par
  case, effondrement, santé à 0, puis fumée et retrait des deux côtés 20 ticks plus tard.
  `PlayerRegistry::withdraw` coupe la vue dans les deux sens sans libérer l'identifiant.
  Un spectateur tué garde son inventaire.
- `death::settle` applique les effets de la mort sur le monde (lieu, butin, orbes, inventaire
  vidé) d'un seul tenant, juste après le coup mortel et avant tout envoi ; `die` ne fait que
  montrer ses paquets. Une connexion coupée à cet instant ne perd et ne double donc rien.
- `death::settle_unfinished`, à l'entrée en jeu : un mort dont le fichier contient encore des
  objets les lâche où il est. Pas d'orbes dans ce cas, le fichier d'un mort garde toujours ses
  niveaux et ne dit pas si elles sont déjà tombées.
- `ItemEntities::burst` éparpille les piles du mort : 0,3 sous les yeux, vitesse
  horizontale uniforme de 0 à 0,5 dans une direction au hasard, 0,2 vers le haut, 40
  ticks avant ramassage. Mesuré sur 518 objets du serveur officiel.
- Un joueur mort n'est plus écouté pour ses mouvements, ses actions et ses clics ;
  le chat et les commandes passent. `/kill` ne compte pas les cibles déjà mortes.
- Blesser un autre joueur : `PlayerRegistry::hurt(uuid, source, montant)` dépose le
  coup dans sa session, qui seule modifie ses jauges.
- Réapparition (`respawn.rs`) : point donné par `landing.rs`, jauges neuves, position de
  mort rappelée au client, paquets dans l'ordre capté sur le serveur officiel. Les
  observateurs reçoivent un nouvel `add_entity` par `PlayerRegistry::reenter`.
- Après une réapparition, mouvements et actions sont ignorés jusqu'à `player_loaded`
  (60 ticks au plus) ; seul le changement de case de la barre passe.
- Difficulté (`difficulty.rs`) : clé `difficulty` de `server.properties` au lancement
  (`normal` par défaut, `easy` en vanilla), `/difficulty` et le menu du client ensuite
  (permission 2). Le verrou bloque le menu, pas la commande.
- Relevé sur le serveur officiel : au redémarrage `server.properties` reprend la main sur
  `/difficulty`, le verrou reste. Il est gardé dans `level.json` (`difficulty_locked`),
  à côté de l'identité du monde.
- Milieu du joueur (`surroundings.rs`) : seule lecture du monde de la survie. Un chunk
  non chargé et une position hors du monde comptent comme de l'air, rien n'est généré.
- Chute (`fall.rs`) : distance cumulée à chaque paquet de mouvement, remise à zéro par
  l'eau, le vol, les blocs grimpables et ceux qui ralentissent. Un trajet qui traverse
  un bloc grimpable, une toile ou un buisson de baies remet aussi à zéro ; il est suivi
  sur 64 blocs au plus. `/tp` garde la distance, comme le serveur officiel.
- Mesuré sur le serveur officiel : le bloc de slime ne blesse pas non plus un joueur
  accroupi, et la pointe `sulfur_spike` se comporte comme un bloc ordinaire.
- Posture : debout, accroupi ou à plat ventre, choisie en fin de tick selon la place.
  Elle fixe la boîte du corps et la hauteur des yeux de la survie. Sans elle, un joueur
  qui rampe sous un bloc étoufferait. La nage au sprint couche aussi le joueur : elle commence
  un tick après que l'œil est sous l'eau et dure tant qu'il sprinte en touchant l'eau. En vol,
  ni accroupi ni nage. `Gait` rejoue les 17 situations du jar au tick près (`player-postures.json`).
- La posture passe dans `Slot::posture`, que lisent les créatures (boîte, œil, portée, tiers du corps
  visé par un squelette), les coups, les flèches et les explosions. La discrétion, elle, suit la touche :
  un joueur plié par un plafond bas se voit d'aussi loin que debout.
- Écarts : la posture à plat ventre n'est pas diffusée aux observateurs, et les élytres ne volent pas
  (sur le jeu, boîte de 0,6 et œil à 0,4 comme à la nage).
- Suffocation : un cube plein étouffe, sauf verre, feuilles, grilles de cuivre, racines
  de palétuvier et fleur de chorus ; boue, sable des âmes, chemin et terre labourée
  étouffent aussi. Liste mesurée sur le serveur officiel (glace, slime et barrière
  étouffent, contrairement à ce que laissait croire le drapeau d'occlusion).
- Noyade : air de 300 à -19, un point par tick, 2 PV quand il atteindrait -20.
- Feu : un compteur au repos à -20. Dans les flammes il monte d'un tick par tick, passe
  à 160 en atteignant 0, puis avance de 1 ou 2 au hasard ; la lave le porte à 300. Brûler
  coûte 1 PV quand il est multiple de 20. L'eau l'éteint, la pluie non. Un feu de camp et
  le magma blessent sans enflammer.
- Le bit « en feu » partage l'octet de l'accroupi et du sprint : il passe par
  `PublicVitals`, jamais par les drapeaux du registre.
- Manger (`eating.rs`) : la main du paquet désigne la pile, chaque main a la sienne. Un
  repas s'arrête au relâchement, à la mort, si la pile change, et au changement de case
  pour la main principale seulement. Bruits de mastication aux voisins (source 7), bruit
  final (source 6) et rot à tous, comme mesuré sur le serveur officiel.
- Le reste d'un repas (bol, fiole) prend la main vide, sinon l'inventaire, sinon il
  tombe au sol. Les effets des aliments ne sont pas appliqués, et un composant
  `food` ou `consumable` modifié par `/give` est ignoré.

## Expérience

### Barre et commandes (`experience.rs`)

- L'expérience d'un joueur vit dans son `Slot` du registre, pas dans sa session : `/experience` lit et
  change n'importe quel joueur sans aller-retour. `registry.with_experience(uuid, |xp| ...)` est le seul
  accès. Le fichier joueur la garde (`XpLevel`, `XpP`, `XpTotal`) : posée dans le `Slot` juste après
  l'inscription, relue dans le `Slot` à chaque sauvegarde. Une valeur hors bornes est ramenée dans les
  bornes et le fichier d'origine est copié.
- Progression en `f32`, dans l'ordre d'opérations de vanilla : les valeurs attendues des tests ont été
  relevées sur le jar 26.3, bit pour bit. Le total est un compteur de points qui déborde comme en Java,
  puis est ramené à 0 : ce n'est pas la somme des niveaux, et `set` n'y touche pas.
- `experience::tick` envoie `set_experience` une fois par tick au plus, en dernier : quand le total a
  changé, ou après tout changement de niveau. À l'arrivée et à la réapparition, la barre part à sa place
  dans la suite de paquets de la survie, par `bar_payload`, et `tick` ne la répète pas.
- Son de niveau : seulement quand des niveaux sont donnés (les points passent par là), sur un multiple
  de 5, plus de 100 ticks après le précédent. Les 100 premiers ticks après l'arrivée sont donc muets.
- `set <n> points` est refusé à chaque joueur dont le niveau demande `n` points ou moins ; le retour ne
  compte que les joueurs servis.

### Orbes (`orb_entity.rs`, `orb_physics.rs`)

- `registry.drop_experience([x, y, z], points)` est la seule façon de lâcher de l'expérience dans le
  monde. Le point est la position exacte des orbes : ajouter soi-même le demi-bloc pour un bloc.
- La somme est découpée en valeurs fixes (2477, 1237, ... 3, 1). Une orbe porte une valeur et un nombre
  d'exemplaires. Deux orbes ne fusionnent que si elles ont la même valeur et si leurs numéros d'entité
  diffèrent d'un multiple de 40 : à la création, puis tous les 20 ticks.
- Suivi réseau et abonnement des spectateurs partagés avec les objets au sol (`presence.rs`) ; mouvement
  et collisions partagés dans `item_physics.rs`, où `Body` porte sa taille et sa gravité.
- Une apparition (délimiteur, entité, données, délimiteur) part en une seule trame, `Presence::arrival` et
  `spawn_bundle`. En quatre envois, la fermeture d'un coffre ou un lot voisin pouvait se glisser au milieu.
- Une orbe suit le joueur le plus proche à moins de 8 blocs et le garde tant qu'il reste à portée. La
  portée se mesure aux pieds, la traction vers la mi-hauteur des yeux. Un spectateur ne compte pas. Un
  mort n'attire rien, mais s'il est le plus proche il cache le vivant plus loin, comme sur le serveur
  officiel.
- Feu, lave et cactus : les blocs touchés sont ceux du volume balayé pendant le tick, axe par axe, départ
  compris. Une orbe a 5 points de vie.
- Ramassage dans `experience::tick` : une orbe tous les deux ticks, au hasard parmi celles touchées, un
  seul exemplaire à la fois. `take_item_entity` part à tous, la suppression quand le compte tombe à 0.
- `tests-data/orb-physics.json` : 100 cas relevés sur le jar 26.3 par `tools/OrbProbe.java` à partir de
  `orb-physics-cases.json`, reproduits à 1e-12 près. La sonde rejoue d'abord les cas de
  `item-physics.json` et les compare au relevé du serveur officiel.
- Écart : les orbes ne sont pas sauvegardées, comme les objets au sol.

### Mort

- `experience::spill`, appelé par `death::settle`, lâche 7 points par niveau, 100 au plus, aux pieds du
  mort. La barre reste affichée jusqu'à la réapparition, où `lose` la remet à zéro.
- Un spectateur tué, ou tout joueur avec `keep_inventory`, ne lâche rien et garde ses niveaux. Relevé sur le
  jar 26.3, comme les points.

### Expérience des blocs (`digging.rs`)

- Tirée après le butin, avec le même droit au butin (bon outil, survie), et lâchée au centre du bloc. Les
  bornes viennent de `block_experience.json` (crate protocole).
- Toucher de soie la met à zéro (`Tool::block_experience`), sauf pour le générateur de monstres.

## Créatures (`creatures/`)

Vache, cochon, mouton, poule, zombie, araignée, creeper et squelette : tick de corps, déplacement, blocs
traversés, eau et lave, poussée, dégâts, mort, disparition, paquets, objectifs, navigation, naissance,
apparition et sauvegarde.
`registry.spawn_creature(nom, position)` pose une créature nue, sans apparition finale : il sert aux
tests.

- `roster.rs` : registre du monde et paquets. Un tick montre d'abord l'état du tick précédent, puis fait
  vivre. Le verrou des joueurs n'est tenu que pendant `meet` (spectateurs et positions). `herd.rs` range
  les créatures par section de 16 blocs, dans l'ordre d'arrivée que suit la poussée du jeu.
- `terrain.rs` : `Terrain` est la seule vue du monde. `Ground` lit le vrai monde, le test de rejeu lit un
  terrain décrit dans le relevé.
- Deux aléas : `Creature::dice`, propre à chaque créature, et celui du niveau dans `Scene::dice`. L'ordre
  et le nombre de tirages sont ceux du jeu, y compris pour les sons que personne n'entend.
- Hauteurs de marche : `collision_cuts` donne les coupes internes d'une forme, plus fines que ses boîtes
  pour 72 formes (`shape_cuts.json`, relevé par `tools/CutsProbe.java`).
- Pensée (`mind.rs`) : `urges.rs` fait tourner les objectifs (un fichier chacun dans `drives/`), puis
  viennent `navigator.rs`, `steering.rs` (marche, saut) et le regard. Un objectif dit ses verrous et ses
  débuts et fins ; en ajouter un, c'est un fichier et un nom dans `urges!`. L'ordre par espèce est dans
  `habits.rs`. `Mind::targets` (`Habits::hunts`) choisit la cible, puis `Mind::urges` agit.
- Un tick sur deux ne fait que prolonger les objectifs, selon la parité de l'identifiant d'entité.
- Chemin : `footing.rs` (type d'une case), `walker.rs` (voisins d'un nœud), `route.rs` (A*). Aller vers
  une créature sans trouver de chemin garde l'ancien (`Being::follow`) ; vers un point, il est perdu (`go`).
- Un bloc qui change de forme de collision près du chemin le fait recalculer, 21 ticks au plus tôt après
  le dernier calcul (`Navigator::disturb`, nourri par `Simulation::tick`).
- Contact : un cube plein touche dès le premier bit, toute autre forme au-delà de 1e-7 (`obstacles`).
- `replay.rs` rejoue `tests-data/creature-lives.json` : 72 vies relevées sur le jar 26.3, 11 089 ticks.
  L'intention est calculée. Objectifs, chemin, entrées, position, vitesse, angles, contact, chute, santé,
  feu, âge, amour, œuf et graines sont comparés au bit près. Les lignes sont du texte : `serde_json`
  arrondit certains `f64` d'un dernier bit. `tools/creature_vectors.py` écrit ce fichier et
  `creature-paths.json` depuis les relevés.
- `route_replay.rs` : 150 recherches de chemin, et 80 départs dans une barrière ou une porte
  (`creature-gates.json`, relevé par `tools/PathProbe.java 80 1`), nœud par nœud avec malus et coûts.
  80 autres vers des cibles lointaines (`creature-reaches.json`, `80 7 loin`) : la portée tirée à la
  naissance change la longueur maximale du chemin. Elle change aussi le nombre de nœuds visités, mais
  aucun terrain essayé n'a départagé ce second point.
- Naissance (`Attire::inherit`) : le petit prend la variante d'un des parents, jamais sa voix. Deux laines
  qui se mélangent ne tirent rien ; sinon le tirage vient du niveau pour le mouton, du parent pour les
  autres.
- Suivi : 160 blocs, tous les 3 ticks, ou aussitôt après une poussée, un coup ou un changement de
  métadonnées (`Presence::lively`).
- Une créature vit dès qu'un joueur est à portée de simulation, même si son chunk n'est pas encore
  envoyé : il n'en reçoit alors que les sons.
- Écarts : pluie et décalage des bambous ignorés ; un bloc changé par une créature n'alerte les
  autres qu'au tick suivant.
- À vérifier sur un vrai serveur : un joueur pousse ici la créature une fois par tick, au tour de la
  créature. Dans le relevé, les joueurs de la sonde touchent des animaux sans jamais les pousser :
  `replay.rs` les déclare donc non solides (`Passerby::solid`).
- Disparition : `step.rs`, au début du tick. Un animal ne disparaît pas mais fait le tirage de l'oubli
  dans son propre aléa dès que son inactivité dépasse 600. Une créature persistante (`Care::kept`) ne le
  fait pas, et ne compte plus dans le plafond d'apparition. Un monstre part au-delà de 128 blocs du joueur
  le plus proche, ou par ce tirage au-delà de 32 ; en paisible, au tick suivant, même persistant, sans
  butin.
- Lumière : un `Level` unique sert aux naissances et à la vie du tick, avec le relevé des sections de la
  simulation (`TickingSections`). `Ground` l'interroge par sa `Lamp` ; `is_lit` s'arrête au seuil demandé.
- Coût (2026-12-23, release, deux joueurs, monde plat, animaux qui pensent) : 0,2 ms par tick pour 100,
  1,1 ms pour 500, 5,8 ms pour 2000 ; 2,3 ms pour 500 tous attirés par un aliment. `cargo test --release
  -p verdigris-server cout_d_un_tick -- --ignored --nocapture`.

### Gel (`frost.rs`)

- Neige poudreuse : le gel monte d'un par étape du trajet, donc de deux au tick où la créature entre dans un
  nouveau bloc, jusqu'à 140. Hors de la neige il perd 2 par tick. À 140, un dégât `freeze` de 1 quand l'âge est
  multiple de 40. Une pièce de cuir ou l'espèce squelette empêche de geler, pas de dégeler.
- Allure : -0,05 multiplié par la part de gel, sur `movement_speed`, seulement si le bloc 0,2 plus bas n'est
  pas de l'air. Ce modificateur ne se sauvegarde pas ; `TicksFrozen` oui, s'il est positif. Index 7 des
  métadonnées.
- Le feu et la lave chassent le gel d'un coup, l'eau non. Une créature en feu fond les blocs de neige qu'elle
  touche (événement 2001 par bloc) et s'y éteint. Le son d'extinction accompagne aussi un gel chassé.
- La neige sous les pieds remet la chute à zéro. Après plus de 2,5 blocs, elle porte une fois à 0,9 de haut,
  sans dégât (`pack_snow`).
- Preuves : 34 vies du jar, 4 802 ticks au bit près (`creature-frost.json`, `tools/SenseProbe.java` avec
  `gel`), une poule morte de froid comprise.
- Écarts : un joueur ne gèle pas ; une flèche en feu ne fond pas la neige ; des bottes de cuir ne portent pas
  sur la neige.

### Gestes d'un joueur (`touch.rs`, `roster/gestures.rs`, `care.rs`)

- `touch.rs` reçoit le paquet `interact` : cible connue, drapeau accroupi (posé même hors de portée),
  portée, main. La portée va de l'œil à la boîte, `entity_interaction_range` + 3, sans ligne de vue. Le
  point visé envoyé par le client ne sert pas. Une main inconnue vaut la main principale.
- `roster/gestures.rs` décide du geste sous le verrou des créatures et rend une `Answer` : prix, son,
  balancement renvoyé ou non à l'auteur. `touch.rs` joue le son, paie, montre le bras. Un geste sans effet
  ne répond rien, et n'annule pas ce que le client a prédit. Tout geste accepté remet la charge d'attaque
  à zéro (mesuré).
- Les cases payées passent par `Fighter::scuff` : elles partent à la fin du tick du joueur, après les sons.
- L'auteur n'entend pas la traite ni la teinture, son client les joue. Il ne reçoit son balancement que pour
  un adulte nourri, un œuf et une tonte.
- `ForcedAge` (`Care::debt`) ne sert que si un mouton qui broute arrive à l'âge 0. La croissance naturelle
  arrive à 0 sans le lire (mesuré).
- Minuteries d'un petit : 40 ticks après un repas (une particule tous les 4, pas relancée par un second
  repas) et 40 après un pissenlit doré (tous les 2, nouveau pissenlit refusé jusque-là). Elles tournent
  dans `sparkle`, juste avant la croissance, repas d'abord. La hauteur des particules du pissenlit se
  calcule depuis les pieds puis monte d'une taille : l'ordre des additions change le dernier bit.
- La quantité de laine vient de la séquence nommée `minecraft:shearing/sheep`, l'élan de chaque laine de
  l'aléa du mouton.
- La selle part dans `set_equipment`, emplacement 7, dans le lot d'apparition puis à chaque changement.
- Preuves : 102 gestes, 200 tontes et 65 vies après un geste (3 764 ticks), tirages et particules au bit
  près. `tests/creatures.rs` joue la scène entre deux clients.
- Écarts : pas de monte (12 des 102 gestes montent un cochon sellé, rien ne se passe ici) ; des cisailles ne
  retirent pas la selle ; pas de laisse ; `LoveCause` n'est ni lu ni écrit ; une selle renommée ou
  enchantée redevient une selle ordinaire.

### Coup reçu, mort et butin

- `health.rs` : `hurt` applique un `Hit`, `withstand` ajoute le recul de l'attaquant et l'aura de feu.
  Contrairement à un joueur, une créature garde sa vitesse et accepte un coup de 0. Le recul part au tick
  suivant par le suivi.
- `spoils.rs`, dans l'ordre du jeu : butin, équipement, expérience, événement 3. Un petit animal ne laisse
  rien et ne tire rien pour ces trois étapes, un petit zombie si. L'expérience demande un coup de joueur de
  moins de 100 ticks (`Credit`).
- Trois aléas à la mort : la séquence nommée de la table pour le butin, celui de la créature pour la selle
  et les points, celui du niveau pour la voie de fusion de chaque orbe.
- Les objets et les orbes sont des `Note`, remises au monde une fois le verrou des créatures rendu
  (`hand_over`).
- `loot_creature.rs` : tables `entities/*` de `loot_tables.json`, compilées au démarrage. Butin
  (`enchanted_count_increase`) et cuisson par le feu ou par l'arme y sont.
- `gear.rs` : une selle posée par un joueur porte la chance 2 et tombe toujours. Celle d'une commande
  garde 8,5 % (plus 1 % par niveau de butin) et demande un coup de joueur.
- `tests-data/creature-hits.json` : 240 coups portés par un joueur du serveur officiel, 247 animaux touchés
  (main nue et six armes, enchantements, sprint, critique, balayage, masse, estoc, coups partiels, morts).
  Santé, vitesse, feu, délai, crédit et aléa sont comparés au bit près par `roster/struck_replay.rs`.
  `tests-data/creature-deaths.json` : 2 100 morts, objets, orbes et état des aléas.
- Mesuré en release parmi 1 000 animaux : 1,2 µs par blessure, 8,2 µs par mort, 1,1 µs pour chercher les
  cibles d'un balayage (`cout_d_un_coup`, comme `cout_d_un_tick`).
- Écarts : `DeathLootTable` est gardé mais pas lu ; aucune statistique n'existe dans Verdigris, donc ni
  coup ni mort n'est compté.

### Explosions sur les créatures (`roster/blasted.rs`)

- Un seul tracé contre les collisions, `ray::wall`, pour la vue d'une créature, les flèches et l'exposition à
  une explosion. Le segment est allongé de 1e-7 fois sa longueur à chaque bout : un rayon posé sur une arête
  visite aussi la case d'avant. Mesuré sur 300 000 rayons du jeu, au bit près, dont 3 150 gardés
  (`sight-rays.json`). `raycast.rs` reste pour le regard d'un joueur et les chutes.
- Une créature est une cible comme un joueur (`Who::Creature`) : exposition mesurée jusqu'à ses yeux, dégâts
  par `hurt`, donc protections, butin et expérience, puis poussée même si le coup est refusé. Le joueur qui a
  allumé la TNT a le crédit de la mort. Une créature chargée fait tomber une tête, une seule par explosion.
- `Store::burst` dépose le souffle d'une créature qui disparaît sans mourir : un creeper au bout de sa mèche, ou
  `PlayerRegistry::detonate(id, chargée)`. Il part au début du tick suivant, dégâts `player_explosion`, butin
  des blocs usé.
  Son nom reste connu après son départ pour le message de mort (64 derniers).
- `tests-data/creature-blasts.json` : 14 explosions relevées sur le jeu, rejouées par `blasted_replay.rs`.
  42 voisins (santé exacte), 35 tas d'objets et l'état de l'aléa du niveau après chacune. Treize cratères
  sur 14 sont identiques ; dans le dernier, vanilla fait tomber un tapis privé d'appui, pas Verdigris.
- `Charge` dit d'où vient l'explosion et donc quelle règle use le butin. Sans `mob_griefing`, un creeper n'abîme ni
  les blocs ni les objets au sol ; une TNT les abîme toujours.

### Cible et poursuite (`quarry.rs`, `drives/`)

- `Hunt` est la chasse d'une créature : cible, dernier agresseur, bras levés, lance. `Quarry` vise un joueur
  ou une autre créature ; `Scene::mark` donne sa position, ou rien si elle est morte ou partie. Un joueur en
  créatif ou en spectateur reste connu mais n'est plus une cible juste (`Mark::fair`).
- `Stalk` cherche la cible la plus proche, un tirage sur 5 ; `Avenge` répond au dernier coup et prévient les
  zombies voisins qui n'ont pas de cible. L'une et l'autre lâchent à plus de 35 blocs ou sans voir : 62 ticks
  en chasse, 302 en réponse à un coup (mesurés, à un tick près). La vue est calculée une fois par tick et par cible (`Limbs::glimpses`).
- `Brawl` poursuit et frappe, `Batter` casse une porte, `Stomp` cherche et écrase un œuf de tortue, `Joust`
  charge à la lance. Leur ordre dans `habits::ZOMBIE` est celui des tirages du jeu, pas celui des priorités.
- Le chemin d'une poursuite garde sa première case, même déjà dépassée, et un chemin perdu arrête la bête.
- Preuves (`replay.rs`, `creature-hunts.json`) : 17 vies relevées sur le jar, 3 494 ticks au bit près, aléa
  compris : douze zombies en chasse, une porte cassée, un œuf écrasé, une charge à la lance et deux noyades.
  Dix alertes de voisins (`zombie-alarms.json`).
- `strangers.rs` : gabarits de villageois, golem, tortue, loup, zombie momifié, tatou, chat et ocelot, pour les
  tests.
- Écarts : la famille du zombie se limite au zombie et au zombie momifié ; ni le villageois, ni le golem, ni
  la tortue n'existent, donc leurs objectifs ne trouvent rien ; un joueur invisible ou coiffé d'une tête de
  zombie est vu d'aussi loin qu'un autre ; la traversée d'un village manque.

### Coup d'un monstre (`blow.rs`)

- `Scene::deal` suit le chemin des coups entre joueurs. Une créature visée le reçoit tout de suite. Pour un
  joueur, un `Raid` attend la fin du tick des créatures, verrou rendu, puis part par `melee::deliver` :
  armure, bouclier, enchantements, recul, épines et sons sont ceux du combat entre joueurs.
- Le jeu connaît la réponse aussitôt, ici elle arrive après : contre un joueur, le coup est supposé accepté.
  Seuls le freinage d'une arme à recul, le tirage du feu et l'événement 2 d'une lance en dépendent.
- Un zombie en feu, main vide, enflamme sa victime : une chance de 0,3 fois la difficulté locale.
- `roster/renown.rs` donne le nom d'une créature pour le message de mort (`Foe`), et son arme si elle porte un
  nom. Le crédit de mort va au dernier joueur, sinon à la dernière créature, 100 ticks chacun ; une créature
  retirée du monde ne compte plus (mesuré : 98 à 102 ticks, dans les deux ordres).
- `tests/creatures.rs` : un zombie poursuit un joueur en survie devant un voisin en créatif, le frappe
  jusqu'à la mort ; santé, recul, sons, bras levés et message sont lus par les deux clients. Un autre bute
  sur un bouclier, puis se pique aux épines d'un plastron.
- Écart : l'arme d'une créature ne s'use pas.

### Soleil, eau et renforts (`fiend.rs`, `rally.rs`)

- `bask` : le feu au soleil demande la lumière, le ciel libre et le jour. L'eau l'empêche, la neige poudreuse
  aussi dès que le corps la touche (`Creature::powdered`, mesuré sur le jar). Un casque prend l'usure à sa
  place ; un objet incassable protège sans s'user.
- `drowns` : 600 ticks la tête sous l'eau, puis 300 de tremblement (`turns_by`, commun avec le
  gel). Le noyé n'a pas de modèle ici : le zombie part avec l'événement 1040, sans remplaçant.
- `rally` : en difficile, un zombie blessé peut en appeler un autre, 50 essais entre 7 et 40 blocs, avec les
  règles de lumière d'une naissance. Chaque appel retire 0,05 à la chance de l'appelant, autant à l'appelé.
  Le tirage se fait au moment du coup ; pour un coup de joueur, les essais attendent le tick suivant.
- Preuves : 30 appels rejoués sur un vrai monde avec sa lumière, 17 réponses, position et modificateurs
  (`zombie-calls.json`).

### Ramassage (`glean.rs`)

- Un zombie qui en a le droit prend les objets à moins d'un bloc, après le feu au soleil. Une pièce d'armure
  se prend à l'unité, un objet de main par pile entière. Le son d'équipement ne part que si l'objet va dans
  sa propre case ; sinon il va en main vide.
- Meilleur objet : dégâts pour une arme, armure puis robustesse pour le reste ; à égalité, le nombre
  d'enchantements différents, puis l'usure, puis un nom. La malédiction du lien garde la pièce portée.
- Preuves : 16 cas de la fiche et ceux d'une sonde de 50 situations (`zombie-pickups.json`).
- Un squelette préfère l'arc à toute autre arme et refuse toutes les lances (`Habits::prefers`, `shuns`) :
  trois autres cas de la fiche (`skeleton-pickups.json`).

### Porte, œuf et lance (`drives/batter.rs`, `stomp.rs`, `lance.rs`)

- Porte : en difficile, 240 ticks de coups, puis la moitié visée disparaît et l'autre tombe dans le même tick.
  Les portes de cuivre cèdent, celles de fer non (étiquette `mob_interactable_doors`).
- Œuf : la recherche parcourt 47 blocs de côté sur 7 hauteurs, au plus près d'abord. Un zombie ne fend jamais
  un œuf en tombant dessus, les autres créatures si.
- Lance : l'allonge gagnée est la vitesse courante projetée sur le regard de la tête, la vitesse du seuil est
  le déplacement du tick d'avant projeté sur le corps (mesuré sur 19 928 lignes de sonde). Une cible
  traversée trop lentement pour être blessée reste quand même intouchable 10 ticks.
  Même règle pour un joueur, dans le même code (`Charge::touch`).
- Écart : les particules de l'œuf écrasé manquent.

### Araignée (`spider.rs`, `drives/pounce.rs`, `drives/flee.rs`)

- `Habits::arachnid` porte ce qui la distingue : elle grimpe, ignore la toile et marche tout droit quand son
  chemin est fini. `Creature::clings` vaut la collision horizontale du tick, relevée à la fin du tick ; le pas
  suivant la traite comme une échelle. C'est l'octet 1 de l'index 16, vérifié sur le jar.
- Marche tout droit (`Navigator::head_straight`) : toute demande de chemin note sa case avant recalage, même
  en l'air ou sans chemin trouvé. Une fois le chemin fini, elle vise le coin de cette case jusqu'à en être
  proche. Couper le chemin n'oublie pas la case : au tick d'un bond, cette marche s'ajoute à l'élan.
- Lumière 12 ou plus à l'œil : elle ne cherche plus de cible, sans tirage, et abandonne une mêlée une fois sur
  cent par cycle. `Avenge` garde l'agresseur : la cible revient au cycle suivant, la mêlée 20 ticks plus tard.
- `Brawl::dogged` : la poursuite ne demande ni vue ni chemin, seul le coup demande la vue.
- Une araignée sur cent naît sous un squelette (`weave`), à toute difficulté : place et lacet de l'araignée, tête
  tournée au hasard, arc, armure et enchantements tirés comme pour un squelette seul, entre la main gauche de
  l'araignée et l'effet du groupe. Œuf et nuit passent par là. Sa conduite est dans Montures.
- Preuves : 12 vies du jar, 2 490 ticks au bit près (`spider-hunts.json`), l'abandon au jour d'après l'exemple
  de la fiche (`spider_tests.rs`), 300 morts, 60 groupes d'apparition jusqu'au dernier tirage, puis les
  299 cavalières de 12 000 groupes de `tools/BirthProbe.java`, 37 en armure, 63 enchantées, état final des deux
  aléas compris (`spider-risings.json`). `tests/creatures.rs` : une araignée grimpe un mur de trois blocs et
  mord le joueur perché dessus.
- Écarts : les effets d'apparition en difficile (vitesse, force, régénération, invisibilité) sont tirés sans
  être appliqués : une créature n'a pas d'effets de potion ici, le refus du poison non plus n'a donc rien à
  refuser. Le tatou n'existe pas, sa fuite ne sert qu'aux tests.

### Creeper (`fuse.rs`, `drives/swell.rs`)

- `Fuse` porte le sens (+1 ou -1), le gonflement, la durée, le rayon, la charge et l'allumage. `smoulder` fait
  avancer la mèche au début du tick, avant le corps : le creeper explose là où l'a laissé le tick d'avant.
- `Swell` ne décide que du sens. Il commence à moins de 3 blocs de la cible, puis retient cet ennemi-là : il
  renonce à plus de 7 blocs de lui ou sans le voir. Son arrêt ne touche pas au sens.
- Un creeper allumé sans cible montre un sens de -1 à chaque fin de tick et explose quand même au 30e.
- Une chute ajoute sa hauteur fois 1,5 au gonflement, même sans dégât, plafonné à 5 ticks de la fin. Sur
  du slime, chaque rebond compte : 3, 2, 2, 1, 1, 1, 1 après 2,5 blocs (mesuré).
- `Brawl::feigned` : il approche et balance le bras, sans jamais frapper.
- Sans voix ni pas à lui : `Voice::idle` et `Voice::step` peuvent manquer. Ses pas sont ceux du bloc
  (`footsteps.json`, crate protocole).
- Briquet et boule de feu (`creeper_igniters`) l'allument. Le son a une hauteur tirée dans son aléa, et ne part
  qu'aux autres joueurs (mesuré).
- Disque : `Hit::slayer` porte l'espèce du tueur, ou celle du tireur pour une flèche. La table `entities/creeper`
  la compare au tag `skeletons`.
- Preuves : 12 vies du jar, 1 441 ticks au bit près, dont dix explosions avec leurs objets et l'aléa du niveau
  (`creeper-hunts.json`) ; le dégonflement d'après l'exemple de la fiche (`creeper_tests.rs`) ; 300 morts, dont
  51 par un squelette ; 24 groupes d'apparition ; 6 gestes. `tests/creatures.rs` : un creeper s'approche d'un
  joueur, siffle, explose, le tue et creuse le sol.
- Écart : le jeu explose au milieu du tick. Ici le souffle attend le tick suivant : les créatures qui passent
  après le creeper vivent donc un tick avant d'être touchées, et un joueur peut encore bouger pendant 50 ms.
- Écarts : pas de foudre, donc rien ne charge un creeper, mais la charge est lue, gardée et montrée ; pas
  d'effets de potion, donc pas de nuage ; le chat, l'ocelot et la chèvre n'existent pas, la fuite ne sert qu'aux
  tests ; l'index 16 d'un creeper allumé sans cible n'est pas renvoyé à chaque tick, sa valeur ne changeant pas.

### Squelette (`skeleton.rs`, `drives/volley.rs`, `shade.rs`)

- `Volley` : arc tendu 20 ticks, tir si la cible est vue, puis 40 ticks d'attente, 20 en difficile. L'attente
  est fixée au moment où l'équipement change (`Creature::rearmed`), pas à celui du tir. Après 20 ticks de vue
  à moins de 15 blocs, la créature s'arrête et tourne autour de la cible (`Steering::sidle`), recule sous
  7,5 blocs et avance au-delà de 13. Sans arc en main, `Brawl::steady` prend la suite : la mêlée du zombie,
  bras toujours levés.
- Pas de côté : le type de la case visée se lit sur elle seule, sans l'emprise de la créature, contrairement à la
  fiche du socle (mesuré sur une araignée le long d'une barrière et un squelette sous des poutres).
- `wear` compte comme un changement d'équipement et coupe le tir en cours dans le même tick ; `refit`, l'usure
  d'un casque au soleil, non. La mort relâche l'arc et la lance. L'index 8 garde le bit de la main gauche une fois l'arc
  relâché (les trois mesurés sur le jar).
- La flèche part dans `Strife::shots`, puis vers `Arrows::launch` une fois le verrou des créatures rendu, après
  les coups du tick. Munition : la flèche tenue dans l'autre main, sinon une flèche ordinaire ; ni elle ni
  l'arc ne s'usent.
- Soleil : `Lurk` coupe un chemin à la première case à ciel ouvert, `Shelter` cherche un abri quand la créature
  brûle sans cible. Une case d'abri sombre est refusée, comme dans le jeu. `Flee` s'écarte d'un loup.
- Poudreuse : 140 ticks de contact, puis 300 de tremblement, puis l'événement 1048 et le départ, sans
  remplaçant faute de modèle de vagabond. Un contact du corps ou de la tête suffit. En sortir annule tout, et
  une relecture du monde aussi : la conversion sauvegardée repart de zéro (mesuré).
- Preuves : 12 vies du jar, 2 453 ticks au bit près, aléa compris, 11 tirs au bon tick, et deux conversions
  (`skeleton-hunts.json`) ; 300 morts ; 60 groupes d'apparition tirage par tirage, puis 1 000 groupes de
  `tools/BirthProbe.java`, 2 500 squelettes, 241 en armure, 571 enchantés (`skeleton-risings.json`).
  `drives/volley.rs` et `drives/shade.rs` couvrent ce que les vies ne montrent pas : vue perdue derrière un
  mur, bornes de 13 et 15 blocs, chemin coupé au bord de l'ombre. `tests/creatures.rs` : un squelette né d'un
  œuf tire sur un joueur en survie sans l'approcher à moins de 5 blocs, le tue, et le message le nomme chez les
  deux clients.
- Écarts : ni le vagabond, ni le loup, ni le golem, ni la tortue n'existent.

### Montures (`saddle.rs`, `carried.rs`, `passengers.rs`)

- `Saddle` porte les deux bouts du lien, monture et cavalier, et l'espèce de la monture pour le butin. Un seul
  cavalier par monture. `Herd::enter` fait naître un couple, la monture d'abord, que la créature qui entre soit le
  cavalier ou la monture (`Partner`) ; `seat` et `unseat` lient et délient des deux côtés.
- Ordre : la monture fait son tick entier, puis son cavalier fait le sien depuis son ancienne place, vitesse
  nulle, et se pose sur elle. À sa propre place dans la liste, il ne regarde que s'il doit disparaître (`Gait`).
- Siège : une table par espèce, vérifiée sur 216 couples du jar (`mount-seats.json`). Le corps suit la monture
  si elle est une poule ou si le cavalier est un squelette ; sinon il garde le sien.
- Conduite : pendant ses objectifs, le cavalier échange son chemin et son contrôle de déplacement avec ceux de
  sa monture. Ce qu'il demande est donc suivi au tick d'après, à la vitesse de la monture. Regard et saut
  restent les siens. Un chemin commencé avant de monter continue et guide la monture.
- Un squelette sur une araignée la mène à 0,3 en approche, 0,075 en pas de côté et 0,36 en mêlée sans arc. Vers
  une cible, l'araignée vise la case même du joueur, là où les autres s'arrêtent une case avant ; un suivi sans
  chemin garde quand même l'allure demandée, pour la marche tout droit. Pendant le pas de côté, l'araignée et le
  squelette se tournent chacun vers le joueur. Changer d'arme arrête la mêlée, donc le chemin de l'araignée.
- Une monture montée n'a plus que ses objectifs de cible, au plus tard cinq ticks après. Elle ne nage donc pas :
  une poule montée coule (mesuré). Elle n'est plus poussée, et le couple ne se pousse pas entre lui.
- Un attaquant monté frappe depuis la boîte de sa monture en largeur et la sienne en hauteur ; une lance montée
  recule de 2 blocs de plus (mesuré, absent des fiches).
- Fins : un cavalier mort reste assis ses 20 ticks pendant que la monture marche ; une monture morte le garde
  20 ticks, puis il descend sur place et vit son tick. En paisible il part seul, la poule reste. Une chute ne le
  blesse pas. Il ne disparaît pas de loin, mais part au même tick que sa monture.
- Étouffement : les passagers comptent pour le tirage, pas pour le dégât. Un petit monté laisse les œufs de poule
  au sol, pas ceux de tortue.
- Réseau : `set_passengers` ferme le lot d'apparition de chacun des deux, part encore au premier passage, puis
  à chaque changement. Le cavalier n'envoie que ses angles, et sa vitesse quand il est frappé (`jolted`),
  jamais quand il est bousculé ; à la descente, une position exacte.
- Sauvegarde : le cavalier est écrit dans `Passengers` de sa monture, à la place de celle-ci en x et z, et suit son
  chunk. Un passager d'une espèce inconnue, ou en trop, reste tel quel dans les données de la monture.
- Tous les paquets de position partent désormais avant le premier tick de créature, comme sur le jeu.
- Preuves : 28 vies du jar, 6 070 ticks au bit près (`mount-rides.json`, `tools/RideProbe.java`), dont chasse, morts,
  mare, chute, tunnel, bousculade, lance, araignée et cochon montés ; dix sont des cavalières : tirs au bon tick,
  épée, mur, soleil, joueur qui marche, arme changée en route, mort de l'une ou de l'autre. 13 montures dans les
  1 000 groupes de zombies, dont 5 poules déjà là. `roster/cavalry_tests.rs` : une cavalière sortie d'un œuf
  s'annonce dans l'ordre du jar, approche un joueur et lui tire dessus.
- Écarts : un joueur contre un couple est poussé après les créatures, alors que le jeu suit l'ordre d'arrivée
  dans la section : dernier bit de la vitesse. Un cavalier dont le chunk n'est plus simulé suit quand même sa
  monture (non mesuré). Un joueur ne monte rien, la laisse n'existe pas.

### Coût d'une poursuite

- 2026-12-23, release, monde plat, un joueur, 200 créatures, temps par tick moyen puis au 99e centile :
  zombies derrière un joueur qui court 1,6 et 2,3 ms, autour d'un joueur immobile 0,8 et 1,7 ms, sans cible
  0,9 et 2,2 ms, vaches 0,5 et 0,8 ms (`cout_d_une_poursuite`, comme `cout_d_un_tick`).
- Araignées, même mesure : 1,6 et 3,1 ms derrière un joueur qui court, 0,7 et 1,1 ms autour d'un joueur
  immobile, 0,7 et 1,2 ms sans cible. Le tick d'une nuit remplie n'a pas bougé avec elles : même moyenne à
  1 % près à dix joueurs, avant et après, mesurées à la suite.
- Creepers, même mesure, avec une mèche qui n'aboutit pas : 1,1 et 1,7 ms derrière un joueur qui court, 0,5 et
  0,8 ms autour d'un joueur immobile, 0,6 et 0,9 ms sans cible.
- Squelettes, resserrés sur 24 blocs pour que presque tous chassent (198 sur 200) : 1,0 et 1,6 ms flèches
  comprises, que le joueur coure ou non, 0,6 et 1,0 ms sans cible. Leurs flèches les touchent entre eux et ils
  se vengent, comme dans le jeu ; la mesure leur rend la vie à chaque tick, sinon ils s'entretuent.
- Montures : rien de mesurable à population égale, sur les treize cas de cette mesure. Nuit remplie à dix joueurs,
  six passages avant et six après : 1,71 et 1,74 ms à plat, 3,2 et 3,6 ms sur le relief, où la population tirée au
  hasard fait varier un passage de 3,0 à 4,0 ms.
- Cent cavalières, araignée et squelette comptés, même terrain resserré que les squelettes : 1,0 et 2,0 ms, 0,8 et
  1,4 ms sans cible. Rien de mesurable sur les autres espèces ni sur la nuit remplie : machine partagée, médiane
  de huit passages alternés avant et après, dix joueurs, 2,41 et 2,40 ms à plat, 4,8 et 4,5 ms sur le relief.

### Séquences aléatoires nommées (`sequences.rs`)

- `registry.sequences.with(nom, |alea| ...)` : une suite par nom, partagée par tout le monde et sauvegardée
  dans `data/minecraft/random_sequences.dat`, au format du jeu. Un fichier illisible est mis de côté.
- Le butin des blocs et des coffres ne passe pas encore par elles.

### Apparition

- Apparition finale (`arrival.rs`, `coat.rs`) : variante selon le biome, voix, laine, petit, portée,
  gaucher. `tests-data/creature-births.json` rejoue 96 groupes du jar, 192 créatures : tirages, résultats
  et état final de l'aléa identiques.
- Difficulté locale (`peril.rs`) : difficulté, horloge réglable de l'Overworld, temps habité du chunk et
  lune. Les 398 cas relevés sur le jar sont identiques au bit près.
- Zombie (`zombie.rs`, `outfit.rs`) : `arrival::join` ajoute à la suite commune le ramassage, le petit
  tiré une fois par groupe (`Band`), l'équipement, les enchantements et les attributs. Preuves :
  60 groupes de la fiche tirage par tirage (`zombie-births.json`), puis 1 000 groupes tirés par `tools/BirthProbe.java` (`zombie-risings.json`) :
  2 500 zombies, 321 équipés, 216 enchantés, attributs, équipement et état final des deux aléas au bit
  près. Le squelette passe par les mêmes fonctions, avec son arc.
- Petit sur une poule : un tirage sur vingt monte la première poule libre à portée, adulte ou poussin ; s'il
  n'y en a pas, rien, sans second tirage. Sinon un tirage sur vingt crée une poule, avec sa propre apparition
  finale. Elle garde `IsChickenJockey` : pas de ponte, dix points d'expérience, et elle disparaît comme un
  monstre, même une fois son cavalier parti.
- Halloween : le 31 octobre, citrouille sur une tête nue, chance de chute nulle. 300 groupes de zombies et 300
  de squelettes nés ce jour-là sur le jar se rejouent tirage par tirage (`festive-births.json`). Écart : le jar
  prend le jour dans le fuseau de la machine (mesuré), Verdigris en temps universel, faute de fuseau local.
- À la génération (`nursery.rs`, appelé par `DecoratedGenerator::generate`, hors verrou) : aléa semé par
  la position du chunk, apparition finale dans un second aléa propre au chunk. Un chunk lu sur le disque
  n'en reçoit pas, un monde plat non plus (comme vanilla, relevé sur 81 chunks).
- `tests-data/creature-nurseries.json` : 1 176 chunks d'un monde du jar, 1 168 identiques. Les huit autres
  sont nommés dans le test : six ont une végétation différente, deux une espèce absente qui décale la
  suite. Le test complet est `les_troupeaux_de_vanilla_sont_tous_la`, avec `--ignored` (80 s).
- Naturelle (`roster/wild.rs`) : `CATEGORIES` donne plafond, période, portée, nature et liste du biome des
  monstres (70, chaque tick) puis des animaux (10, tous les 400 ticks). `habitat.rs` porte la place et les
  deux règles, `is_pasture` et `is_dark`. Activée par `with_natural_spawning`, que seul `run_configured`
  appelle. 26.3 n'a pas de clé `spawn-animals`.
- Le plafond global ne se lit qu'au début du tick, la part de chaque joueur à chaque naissance : une nuit
  qui commence donne donc de 70 à 81 zombies d'un coup, comme sur le jar.
- `is_dark` : ciel plein au-dessus d'un tirage sur 32, refus ; un bloc éclaire la case, refus ; lumière du
  moment au-dessus d'un tirage sur 8, refus. Sous l'orage, l'assombrissement vaut 10 (`Moment::gloom`).
- Nuits comparées au jar (`creature-nights.json`, 4 000 ticks par scène) : zombies par tick 72,1 ± 2,0
  contre 72,2 ± 2,2 de nuit, 27,7 contre 28,0 au crépuscule, 69,8 contre 69,7 sous l'orage, 19,6 contre
  19,5 entre des lampes, aucun de jour. Distances et hauteurs concordent. La suite en joue 60 ticks par
  scène ; `les_nuits_ressemblent_a_celles_du_jar_sur_4000_ticks` les joue tous, avec `--ignored`. Même
  comparaison pour les araignées, les squelettes et les creepers de nuit (`spider-nights.json`,
  `skeleton-nights.json`, `creeper-nights.json`), qui ne naissent jamais dans l'eau.
- Le relevé des creepers a d'abord compté 4 000 ticks du jar, et le test long échouait : écart-type de 2,35
  ici contre 2,08, soit 0,0002 au-delà de la tolérance. Hasard d'échantillonnage : 96 000 ticks d'ici donnent
  2,17, deux relevés du jar de 24 000 ticks 2,23 et 2,18. Le relevé court est remplacé par le dernier long,
  la tolérance n'a pas bougé. Même histoire pour les araignées : 2,72 ici contre 2,40 sur 4 000 ticks, mais 2,59
  sur douze graines d'ici, montées ou non, et 2,54 et 2,59 sur 24 000 ticks du jar.
- Temps habité (`inhabit`) : chaque tick, +1 pour les chunks chargés dont le centre est à moins de 128
  blocs d'un joueur non spectateur. Les 796 chunks relevés autour de cinq positions
  (`creature-nights.json`, `tools/SpawnProbe.java`) sont les mêmes. Un chunk que rien d'autre ne modifie
  n'est écrit que toutes les 6 000 unités, à un tick propre à sa position : une coupure lui fait perdre
  au plus cinq minutes de compte.
- Œufs (`roster/egg.rs`) : les huit espèces, au clic droit sur un bloc ou sur un adulte ou
  un petit de l'espèce. Sur un zombie, le petit reçoit le droit de ramasser selon l'aléa du zombie cliqué
  (80 clics relevés, tous identiques). En paisible, un œuf de monstre ne fait rien et reste en main ; sur une
  espèce sans petit, araignée, creeper ou squelette, non plus, et aucun aléa ne bouge (mesuré).
- Écarts : la liste des chunks part triée, vanilla suit une table de hachage ; elle n'est mélangée que si
  une catégorie est essayée ; un chunk n'est jamais déchargé, donc seules comptent les créatures à portée
  de vue ; une espèce du biome sans modèle ici perd son groupe, donc les monstres connus finissent par
  remplir le plafond ; la lumière d'un chunk neuf est calculée sans ses voisins.
- Un liquide dans la boîte interdit la naissance : la règle ne compte que pour une espèce large d'un bloc ou
  plus. Mesuré avec des araignées autour de cases d'eau (`spider-nights.json`, 4 000 ticks) : jamais sur les
  huit cases voisines, et jamais deux araignées qui se touchent. `un_monstre_ne_nait_ni_dans_l_eau_ni_contre_un_autre`
  compare les places prises, squelettes et creepers compris ; les nuits des quatre espèces passent le même test.
- Coût (2026-12-23, release, vue 10, `cout_des_naissances`), moyenne par tick des naissances puis de toutes
  les créatures. Un joueur, nuit : 0,03 et 0,16 ms sur le plat (81 créatures), 0,03 et 0,49 ms sur le relief
  (118). Un joueur, jour : 0,25 et 0,39 ms, 0,09 et 0,67 ms. Dix joueurs, nuit : 0,26 et 1,2 ms (527), 0,34
  et 2,8 ms (623). De jour sur le plat le plafond n'est jamais atteint, les 289 chunks sont donc essayés à
  chaque tick : c'est le cas le plus cher. Pour les chunks neufs, 4 ms sur 400, qui en prennent 3 500 à
  générer.

### Sauvegarde

- `record.rs` écrit une créature en NBT sous les noms de vanilla. Un champ inconnu est gardé tel quel et
  réécrit.
- `roster/lodging.rs` : à chaque écriture, une créature va dans le chunk où elle se trouve. Son chunk
  d'origine et le nouveau partent dans le même lot. Un identifiant déjà présent n'entre pas deux fois.
- `lot.rs` : le lot est d'abord écrit en entier dans `chunks.lot`, puis réparti. Une coupure avant laisse
  l'ancien état, une coupure après se termine au démarrage. Un lot illisible est mis de côté.
- Un couple monté tient en un seul enregistrement, dans le chunk de la monture (voir Montures).
- Les flèches vont dans la même liste que les créatures, sous leur nom vanilla : le format du chunk ne change
  pas. `Muster` porte les deux, `adopt` rend les flèches qu'il trouve à `Arrows::adopt`.
- `saving.rs` : l'écriture périodique sort de la boucle de jeu, seul le relevé y reste (0,1 ms pour 1 000
  créatures sans changement, 2,6 ms si toutes sont à écrire). Un tour encore en cours fait sauter le
  suivant. Position, santé, variante ou minute d'âge salissent un chunk ; l'orientation et le reste
  attendent l'arrêt ou le changement suivant.

## Flèches (`arrows/`)

- Entrée unique : `Arrows::launch(registry, Shot { from, toward, power, spread, weapon, ammo, shooter, .. })`.
  L'arme donne Puissance, Frappe, Flamme et Perforation. `Shot::of_creature` prépare le tir d'un squelette
  (visée, dispersion selon la difficulté, dégâts tirés). `Shot::loosed` est le départ, sans réseau ni monde.
  La vitesse connue d'un joueur s'ajoute à sa flèche, sauf à l'arbalète.
- La flèche est montrée dès `launch`, sous le verrou `slots` : le son et les cases du tireur partent après elle.
- `flight.rs` est le vol, sans réseau ni monde : il ne parle qu'au trait `Field`. `range.rs` le réalise en
  jeu, `replay.rs` le rejoue depuis un relevé. `passage.rs` (blocs traversés dans l'ordre du jeu) sert aux
  flèches et aux créatures.
- Une créature est frappée aussitôt (`Creatures::shoot`). Un joueur l'est par sa propre tâche : la flèche
  s'arrête (`Ruling::Awaited`), la réponse est lue au tick suivant et le vol reprend où il en était, y
  compris pour les victimes suivantes d'une flèche qui perce. Un joueur parti répond « refusé ».
- Verrous : `slots`, puis `arrows`, puis `creatures`. Jamais l'inverse : une créature tire une fois le
  verrou des créatures rendu (`Strife::shots`).
- Suivi : 64 blocs, tous les 20 ticks, position et angles à chaque passage même sans mouvement
  (`TrackedState::insistent`), et aussitôt après un rebond ou un changement de métadonnées.
- Une flèche sans tireur est sa propre coupable (`DamageSource::culprit`) et se nomme dans le message de mort.
- Une flèche plantée vit 1 200 ticks et retombe si son bloc change et que rien d'autre ne la tient. Le
  ramassage suit la même voie que les objets (`pick_up_items`), après les 7 ticks de secousse.
- `tests-data/arrow-flights.json` : 27 vols relevés sur le jeu, 601 ticks, 378 pas de tirage et 13 coups,
  position, vitesse, angles et aléa au bit près. `tests-data/skeleton-shots.json` : 40 tirs de squelette,
  direction au bit près, vitesse et dégâts dans les bornes du tirage.
- Coût (2026-12-23, release, deux joueurs) : 0,4 ms par tick pour 1 000 flèches plantées, 0,2 ms de plus
  pour 200 en vol (`cout_de_deux_cents_fleches_en_vol_et_mille_plantees`).
- Écarts : le son, la note chez le tireur et le retrait d'une flèche qui a touché un joueur partent un tick
  plus tard que dans vanilla ; le butin ignore l'enchantement Butin de l'objet que tient le tireur ; après
  un redémarrage, le paquet d'apparition ne nomme plus le tireur.
- Manquent : le compteur de flèches dans le corps, les blocs qui réagissent à une flèche (cible, cloche, TNT
  et feu de camp par une flèche en feu), la pluie qui l'éteint, les portails, la poussée d'une explosion.
- À faire : trident, objets jetés, potions, distributeur, fusées d'arbalète, effet des flèches à effet et
  spectrales : elles se tirent, se comptent et se ramassent, sans agir, et une flèche à effet n'envoie pas sa
  couleur (index 11).

### Arc et arbalète d'un joueur (`quiver.rs`, `volley.rs`, `bow.rs`, `crossbow.rs`)

- L'arme levée est un `Raised`, comme le bouclier et la lance : `brandish.rs` la lève, la compte et la relâche,
  un changement de case, un échange, un jet ou la mort l'annule.
- `quiver::draw` cherche la munition : main gauche, main droite, barre et sac, puis les pièces portées des pieds
  à la tête. Une flèche gratuite (créatif, Infinité, Tirs multiples) porte `intangible_projectile` et ne se
  ramasse qu'en créatif.
- `volley::fire` prépare les tirs et use l'arme après chacun : une arme qui casse perd le reste de la salve.
  `bow::shoot` et `crossbow::discharge` lui donnent la direction et la force, sans réseau.
- Les tirages de la salve viennent de l'aléa de la session, le ton des tirs d'arbalète de `Fighter::own_rng` ;
  chaque flèche a le sien.
- Arc : flèche, casse, son au relâchement, puis au tick bras baissé, cases du joueur par ordre croissant,
  équipement aux autres. Les deux mains partent dans un seul `set_equipment`.
- Arbalète : la charge finit seule un tick après le seuil (25, 20, 15, 10, 5, 1 ticks selon Charge rapide) ;
  la relâcher au seuil la charge aussi. Les autres la voient chargée dans le tick, le joueur au suivant.
- Au tir, le son précède chaque flèche ; puis tout l'inventaire, ou la case seule si un objet est encore levé,
  puis l'accusé (`Fighter::owe`). Le lacet est celui du tick précédent (`Fighter::head`), le tangage non.
- `Cues` retient que les sons de charge ont joué, pour tout le serveur et non par joueur, comme le jeu : deux
  joueurs qui chargent ensemble se les répètent ou se les coupent.
- `aim::swung` écarte les flèches d'arbalète autour du haut du regard, dans l'ordre de calcul du jeu : un autre
  groupement des termes change le dernier bit. L'arc écarte le lacet.
- Une charge tient au plus 1 024 projectiles (`component_shape.rs`) : au-delà, le paquet est refusé comme sur
  le jeu. Un créatif ne peut donc pas tirer un nombre quelconque de flèches d'un seul coup.
- Preuves : `player-shots.json` (500 tirs d'arc, 2 000 d'arbalète dont 1 516 à Tirs multiples), départ, vitesse,
  angles, usure, tons et aléa au bit près ; `player-ammo.json` (48 combinaisons, 80 rangements, sept niveaux de
  Charge rapide, 12 arbalètes chargées comme le jeu les écrit).
- Écarts : une fusée n'est ni chargée ni tirée, et l'arbalète qui en contient une ne fait rien ; un échange de
  mains envoie `set_equipment` au lieu de l'`entity_event` 55 ; une arbalète tirée sans être relâchée se montre
  rechargée à son joueur un tick trop tôt ; les statistiques ne comptent rien.
