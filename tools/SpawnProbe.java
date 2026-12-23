import com.mojang.authlib.GameProfile;
import io.netty.channel.ChannelFutureListener;
import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.TreeMap;
import java.util.StringJoiner;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicReference;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.resources.Identifier;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.DifficultyInstance;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.chunk.LevelChunk;

public class SpawnProbe {
    static final int REACH = 10;
    static final int LAMP_STEP = 20;
    static final int POND_STEP = 6;
    static String kind = "zombie";
    static int nights = 20;
    static ServerLevel level;
    static MinecraftServer server;

    static Object hidden(Object owner, Class<?> type, String name) throws Exception {
        Field field = type.getDeclaredField(name);
        field.setAccessible(true);
        return field.get(owner);
    }

    static MinecraftServer running() throws Exception {
        for (Thread thread : Thread.getAllStackTraces().keySet()) {
            if (!thread.getName().equals("Server thread")) continue;
            Object holder = hidden(thread, Thread.class, "holder");
            Object task = hidden(holder, holder.getClass(), "task");
            if (task == null) continue;
            for (Field field : task.getClass().getDeclaredFields()) {
                field.setAccessible(true);
                Object value = field.get(task);
                if (value instanceof AtomicReference<?> reference) value = reference.get();
                if (value instanceof MinecraftServer found) return found;
            }
        }
        return null;
    }

    static ServerPlayer visitor(int rank, double x, double z) {
        GameProfile profile = new GameProfile(new UUID(0, 7 + rank), "Sonde" + rank);
        ServerPlayer one = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
        Connection link = new Connection(PacketFlow.SERVERBOUND) {
            @Override
            public void send(Packet<?> packet, ChannelFutureListener listener, boolean flush) {
            }
        };
        new ServerGamePacketListenerImpl(server, link, one, CommonListenerCookie.createInitial(profile, false));
        one.snapTo(x, -60.0, z, 0.0f, 0.0f);
        level.addNewPlayer(one);
        one.setGameMode(GameType.SURVIVAL);
        return one;
    }

    static void order(String text) {
        server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), text);
    }

    static void set(int x, int y, int z, String name) {
        level.setBlockAndUpdate(new BlockPos(x, y, z), BuiltInRegistries.BLOCK.getValue(Identifier.parse("minecraft:" + name)).defaultBlockState());
    }

    static boolean loaded(ServerPlayer one) {
        int cx = one.chunkPosition().x(), cz = one.chunkPosition().z();
        for (int x = cx - REACH; x <= cx + REACH; x++)
            for (int z = cz - REACH; z <= cz + REACH; z++) if (level.getChunkSource().getChunkNow(x, z) == null) return false;
        return level.getChunkSource().isPositionTicking(one.chunkPosition().pack());
    }

    static List<Entity> creatures() {
        List<Entity> found = new ArrayList<>();
        for (Entity one : level.getAllEntities()) if (one instanceof LivingEntity && !(one instanceof ServerPlayer)) found.add(one);
        return found;
    }

    static List<Entity> chosen() {
        List<Entity> found = new ArrayList<>();
        for (Entity one : creatures()) {
            if (EntityType.getKey(one.getType()).getPath().equals(kind)) found.add(one);
            else one.discard();
        }
        return found;
    }

    static void clear() {
        for (Entity one : creatures()) one.discard();
    }

    static String shown(Map<Integer, Integer> counts) {
        StringJoiner out = new StringJoiner(" ");
        counts.forEach((key, count) -> out.add(key + ":" + count));
        return "\"" + out + "\"";
    }

    static void sky(int clock, boolean thunder) {
        order("time set " + clock);
        order(thunder ? "weather thunder 1000000" : "weather clear 1000000");
        level.setRainLevel(thunder ? 1.0f : 0.0f);
        level.setThunderLevel(thunder ? 1.0f : 0.0f);
    }

    static void freeze(boolean frozen) {
        server.tickRateManager().setFrozen(frozen);
        server.tickRateManager().tick();
    }

    static void settle() {
        freeze(false);
        level.tick(() -> true);
        freeze(true);
    }

    static String births(String name, int clock, boolean thunder, List<ServerPlayer> players, int seeds, int ticks) {
        sky(clock, thunder);
        settle();
        sky(clock, thunder);
        settle();
        clear();
        settle();
        clear();
        int total = 0;
        Map<Integer, Integer> distance = new TreeMap<>(), light = new TreeMap<>(), depth = new TreeMap<>(), perTick = new TreeMap<>(), bySeed = new TreeMap<>();
        freeze(false);
        for (int seed = 1; seed <= seeds; seed++) {
            level.getRandom().setSeed(seed);
            int mine = 0;
            for (int now = 0; now < ticks; now++) {
                level.getChunkSource().tick(() -> true, true);
                List<Entity> born = chosen();
                perTick.merge(born.size(), 1, Integer::sum);
                for (Entity one : born) {
                    double nearest = Double.MAX_VALUE;
                    for (ServerPlayer player : players) if (!player.isSpectator()) nearest = Math.min(nearest, player.distanceTo(one));
                    distance.merge((int) nearest / 8 * 8, 1, Integer::sum);
                    light.merge(level.getBrightness(LightLayer.BLOCK, one.blockPosition()), 1, Integer::sum);
                    depth.merge(one.blockPosition().getY(), 1, Integer::sum);
                    one.discard();
                }
                mine += born.size();
            }
            bySeed.put(seed, mine);
            total += mine;
        }
        freeze(true);
        return "{\"name\":\"" + name + "\",\"clock\":" + clock + ",\"thunder\":" + thunder + ",\"darkness\":" + level.getSkyDarken() + ",\"seeds\":" + seeds
            + ",\"ticks\":" + ticks + ",\"total\":" + total + ",\"by_seed\":" + shown(bySeed) + ",\"distance\":" + shown(distance) + ",\"block_light\":" + shown(light)
            + ",\"height\":" + shown(depth) + ",\"per_tick\":" + shown(perTick) + "}";
    }

    static String ponds(int seeds, int ticks) {
        sky(18000, false);
        settle();
        clear();
        settle();
        clear();
        for (int x = -90; x <= 170; x++) for (int z = -122; z <= 138; z++)
            if (Math.floorMod(x, POND_STEP) == 0 && Math.floorMod(z, POND_STEP) == 0) set(x, -60, z, "water");
        int[][] around = new int[POND_STEP][POND_STEP];
        int together = 0;
        freeze(false);
        for (int seed = 1; seed <= seeds; seed++) {
            level.getRandom().setSeed(seed);
            for (int now = 0; now < ticks; now++) {
                level.getChunkSource().tick(() -> true, true);
                List<Entity> born = chosen();
                for (Entity one : born) {
                    if (one.blockPosition().getY() == -60)
                        around[Math.floorMod(one.blockPosition().getZ(), POND_STEP)][Math.floorMod(one.blockPosition().getX(), POND_STEP)]++;
                    for (Entity other : born) if (other != one && other.getBoundingBox().intersects(one.getBoundingBox())) together++;
                    one.discard();
                }
            }
        }
        freeze(true);
        StringJoiner rows = new StringJoiner(",", "[", "]");
        for (int[] row : around) rows.add(java.util.Arrays.toString(row));
        return "{\"overlapping\":" + together + ",\"around\":" + rows + "}";
    }

    static String crowd(int seed, int ticks, int every) {
        sky(18000, false);
        settle();
        clear();
        settle();
        clear();
        level.getRandom().setSeed(seed);
        freeze(false);
        StringJoiner counts = new StringJoiner(" ");
        for (int now = 1; now <= ticks; now++) {
            level.tick(() -> true);
            if (now <= 5 || now % every == 0) counts.add(now + ":" + creatures().size());
        }
        freeze(true);
        clear();
        return "{\"seed\":" + seed + ",\"alive\":\"" + counts + "\"}";
    }

    static String inhabited(List<ServerPlayer> players, int ticks) {
        Map<String, Long> before = new TreeMap<>();
        Map<String, LevelChunk> chunks = new TreeMap<>();
        int far = 14;
        for (int x = -far; x <= far; x++) for (int z = -far; z <= far; z++) {
            LevelChunk chunk = level.getChunkSource().getChunkNow(x, z);
            if (chunk == null) continue;
            chunks.put(x + " " + z, chunk);
            before.put(x + " " + z, chunk.getInhabitedTime());
        }
        freeze(false);
        for (int now = 0; now < ticks; now++) level.getChunkSource().tick(() -> true, true);
        freeze(true);
        clear();
        StringJoiner grown = new StringJoiner(" ");
        for (int z = -far; z <= far; z++) {
            StringBuilder row = new StringBuilder();
            for (int x = -far; x <= far; x++) {
                Long old = before.get(x + " " + z);
                if (old == null) row.append('?');
                else {
                    long gain = chunks.get(x + " " + z).getInhabitedTime() - old;
                    row.append(gain == 0 ? '.' : gain == ticks ? '#' : '!');
                }
            }
            grown.add(row);
        }
        StringJoiner where = new StringJoiner(",", "[", "]");
        for (ServerPlayer one : players) where.add("[" + one.getX() + "," + one.getZ() + "," + one.isSpectator() + "]");
        return "{\"players\":" + where + ",\"from\":" + -far + ",\"rows\":\"" + grown + "\"}";
    }

    static String peril(String difficulty, long clock, long inhabited) {
        order("difficulty " + difficulty);
        order("time set " + clock);
        BlockPos at = new BlockPos(8, -60, 8);
        level.getChunkAt(at).setInhabitedTime(inhabited);
        DifficultyInstance found = level.getCurrentDifficultyAt(at);
        return "[\"" + difficulty + "\"," + clock + "," + inhabited + ",\"" + level.getMoonBrightness(at) + "\",\"" + found.getEffectiveDifficulty() + "\",\"" + found.getSpecialMultiplier() + "\"]";
    }

    static <T> T on(java.util.concurrent.Callable<T> work) throws Exception {
        AtomicReference<T> found = new AtomicReference<>();
        server.executeBlocking(() -> {
            try {
                found.set(work.call());
            } catch (Exception error) {
                throw new IllegalStateException(error);
            }
        });
        return found.get();
    }

    static void record(Path out) throws Exception {
        List<ServerPlayer> players = new ArrayList<>();
        on(() -> {
            freeze(true);
            order("setworldspawn 0 -60 0");
            order("gamerule advance_time false");
            players.add(visitor(0, 40.5, 8.5));
            return null;
        });
        while (!on(() -> loaded(players.get(0)))) Thread.sleep(200);
        if (!kind.equals("zombie")) {
            String night = on(() -> births("nuit", 18000, false, players, nights, 200));
            String wet = on(() -> ponds(20, 200));
            Files.writeString(out, "{\"scenes\":[\n" + night + "\n],\"ponds\":" + wet + "}\n");
            return;
        }
        List<String> perils = on(() -> {
            List<String> lines = new ArrayList<>();
            for (String difficulty : new String[] {"peaceful", "easy", "normal", "hard"})
                for (long clock : new long[] {0, 18000, 71999, 72000, 100000, 258000, 800000, 1511999, 1512000, 3000000})
                    for (long inhabited : new long[] {0, 1, 900000, 3600000, 5000000}) lines.add(peril(difficulty, clock, inhabited));
            for (int step = 0; step <= 8 * 24; step++) lines.add(peril("hard", 1512000 + step * 1000L, 0));
            for (int step = 0; step <= 4; step++) lines.add(peril("hard", 5 * 24000 - 2 + step, 0));
            order("difficulty normal");
            return lines;
        });
        List<String> homes = new ArrayList<>();
        homes.add(on(() -> inhabited(players, 7)));
        for (double[] at : new double[][] {{0.5, 0.5}, {15.99, 8.0}, {-23.7, 31.2}}) {
            on(() -> {
                players.get(0).teleportTo(at[0], -60.0, at[1]);
                level.getChunkSource().move(players.get(0));
                return null;
            });
            while (!on(() -> loaded(players.get(0)))) Thread.sleep(200);
            Thread.sleep(500);
            homes.add(on(() -> inhabited(players, 5)));
        }
        homes.add(on(() -> {
            players.get(0).setGameMode(GameType.SPECTATOR);
            String line = inhabited(players, 5);
            players.get(0).setGameMode(GameType.SURVIVAL);
            players.get(0).teleportTo(40.5, -60.0, 8.5);
            level.getChunkSource().move(players.get(0));
            return line;
        }));
        while (!on(() -> loaded(players.get(0)))) Thread.sleep(200);
        Thread.sleep(500);
        List<String> scenes = new ArrayList<>();
        scenes.add(on(() -> births("nuit", 18000, false, players, 20, 200)));
        scenes.add(on(() -> births("soir", 13188, false, players, 20, 200)));
        scenes.add(on(() -> births("tard", 13350, false, players, 20, 200)));
        scenes.add(on(() -> births("jour", 6000, false, players, 5, 200)));
        scenes.add(on(() -> births("orage", 6000, true, players, 20, 200)));
        List<String> crowds = new ArrayList<>();
        for (int seed = 1; seed <= 10; seed++) {
            int fixed = seed;
            crowds.add(on(() -> crowd(fixed, 400, 40)));
        }
        on(() -> {
            for (int x = -140; x <= 220; x++) for (int z = -170; z <= 190; z++)
                if (Math.floorMod(x, LAMP_STEP) == 0 && Math.floorMod(z, LAMP_STEP) == 0) {
                    set(x, -61, z, "glowstone");
                } else if (Math.floorMod(x, LAMP_STEP) == 10 && Math.floorMod(z, 5) != 0) {
                    set(x, -60, z, "stone");
                    set(x, -59, z, "stone");
                    set(x, -58, z, "stone");
                }
            return null;
        });
        Thread.sleep(8000);
        scenes.add(on(() -> births("lampes", 18000, false, players, 20, 200)));
        Files.writeString(out, "{\"perils\":[\n" + String.join(",\n", perils) + "\n],\"homes\":[\n" + String.join(",\n", homes) + "\n],\"scenes\":[\n"
            + String.join(",\n", scenes) + "\n],\"crowds\":[\n" + String.join(",\n", crowds) + "\n]}\n");
    }

    static void pack(Path world, Path biomes) throws Exception {
        Path pack = world.resolve("datapacks/nuit");
        Path biome = pack.resolve("data/minecraft/worldgen/biome/plains.json");
        Files.createDirectories(biome.getParent());
        Files.writeString(pack.resolve("pack.mcmeta"), "{\"pack\":{\"description\":\"nuit\",\"min_format\":[121,0],\"max_format\":[121,0]}}");
        String plains = Files.readString(biomes.resolve("plains.json"));
        int from = plains.indexOf("\"spawns_by_category\"");
        int open = plains.indexOf('{', from), depth = 0, end = open;
        do {
            char letter = plains.charAt(end++);
            depth += letter == '{' ? 1 : letter == '}' ? -1 : 0;
        } while (depth > 0);
        String only = "{\"monster\":[{\"type\":\"minecraft:" + kind + "\",\"count\":4,\"weight\":90}]}";
        Files.writeString(biome, plains.substring(0, open) + only + plains.substring(end));
    }

    public static void main(String[] args) throws Exception {
        Locale.setDefault(Locale.ROOT);
        if (args.length > 2) kind = args[2];
        if (args.length > 3) nights = Integer.parseInt(args[3]);
        pack(Path.of("world"), Path.of(args[1]));
        Files.writeString(Path.of("eula.txt"), "eula=true\n");
        Files.writeString(Path.of("server.properties"), String.join("\n", "server-ip=127.0.0.1", "server-port=25999", "online-mode=false", "level-type=minecraft\\:flat",
            "max-tick-time=-1", "generate-structures=false", "level-seed=1", "view-distance=" + REACH, "simulation-distance=" + REACH, "pause-when-empty-seconds=0", "difficulty=normal",
            "initial-enabled-packs=vanilla,file/nuit", ""));
        net.minecraft.server.Main.main(new String[] {"nogui"});
        server = running();
        while (server == null || !server.isReady()) {
            Thread.sleep(200);
            server = running();
        }
        level = server.overworld();
        try {
            record(Path.of(args[0]));
        } catch (Exception error) {
            error.printStackTrace();
        }
        Runtime.getRuntime().halt(0);
    }
}
