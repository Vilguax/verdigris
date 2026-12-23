import com.mojang.authlib.GameProfile;
import io.netty.channel.ChannelFutureListener;
import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.MonthDay;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.TreeMap;
import java.util.StringJoiner;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicReference;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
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
import net.minecraft.util.SpecialDates;
import net.minecraft.world.Difficulty;
import net.minecraft.world.DifficultyInstance;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.SpawnGroupData;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.entity.animal.chicken.Chicken;
import net.minecraft.world.entity.monster.zombie.Zombie;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.enchantment.EnchantmentHelper;
import net.minecraft.world.level.GameType;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.Vec3;

public class BirthProbe {
    static final int REACH = 4;
    static final long SPREAD = 0x9E3779B97F4A7C15L;
    static final BlockPos HERE = new BlockPos(8, -60, 8);
    static final EquipmentSlot[] SLOTS = {EquipmentSlot.MAINHAND, EquipmentSlot.OFFHAND, EquipmentSlot.FEET, EquipmentSlot.LEGS, EquipmentSlot.CHEST, EquipmentSlot.HEAD};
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

    static String worn(Mob one) {
        StringJoiner found = new StringJoiner(",");
        for (EquipmentSlot slot : SLOTS) {
            ItemStack stack = one.getItemBySlot(slot);
            if (stack.isEmpty()) continue;
            StringBuilder text = new StringBuilder(slot.getName() + "=" + BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath());
            TreeMap<String, Integer> levels = new TreeMap<>();
            for (var entry : EnchantmentHelper.getEnchantmentsForCrafting(stack).entrySet())
                levels.put(entry.getKey().unwrapKey().get().identifier().getPath(), entry.getIntValue());
            levels.forEach((name, level) -> text.append(" ").append(name).append(":").append(level));
            text.append("*").append(one.getDropChances().byEquipment(slot));
            found.add(text);
        }
        return found.toString();
    }

    static String sheet(Mob one, String ride) {
        double calls = one.getAttributes().hasAttribute(Attributes.SPAWN_REINFORCEMENTS_CHANCE) ? one.getAttributeValue(Attributes.SPAWN_REINFORCEMENTS_CHANCE) : 0.0;
        String flags = (one.isBaby() ? "b" : "") + (one instanceof Zombie zombie && zombie.canBreakDoors() ? "d" : "") + (one.isLeftHanded() ? "l" : "") + (one.canPickUpLoot() ? "p" : "") + ride;
        return "\"" + flags + "\",\"" + one.getHealth() + " " + one.getAttributeValue(Attributes.FOLLOW_RANGE) + " " + one.getAttributeValue(Attributes.KNOCKBACK_RESISTANCE)
            + " " + calls + " " + one.getAttributeValue(Attributes.MAX_HEALTH) + "\",\"" + worn(one) + "\"";
    }

    static String told(Mob one, String ride) {
        String rider = one.getFirstPassenger() instanceof Mob over ? "," + sheet(over, "") : "";
        return "[" + sheet(one, ride) + ",\"" + one.getRandom().nextLong() + "\"" + rider + "]";
    }

    static List<Chicken> chickens() {
        List<Chicken> found = new ArrayList<>();
        for (Entity one : level.getAllEntities()) if (one instanceof Chicken chicken) found.add(chicken);
        return found;
    }

    static List<Zombie> zombies() {
        List<Zombie> found = new ArrayList<>();
        for (Entity one : level.getAllEntities()) if (one instanceof Zombie zombie) found.add(zombie);
        return found;
    }

    static <T extends Mob> T stood(EntityType<T> kind, double east) {
        T one = kind.create(level, EntitySpawnReason.COMMAND);
        one.snapTo(HERE.getX() + 0.5 + east, -60.0, HERE.getZ() + 0.5, 0.0f, 0.0f);
        return one;
    }

    static String birth(EntityType<? extends Mob> kind, long seed, Difficulty difficulty, long clock, long inhabited, float moon, int count, int decoys) {
        order("difficulty " + difficulty.getSerializedName());
        for (Chicken one : chickens()) one.discard();
        List<Chicken> before = new ArrayList<>();
        for (int rank = 0; rank < decoys; rank++) {
            Chicken one = stood(EntityTypes.CHICKEN, 4.0 + rank);
            level.addFreshEntity(one);
            before.add(one);
        }
        DifficultyInstance peril = new DifficultyInstance(difficulty, clock, inhabited, moon);
        level.getRandom().setSeed(seed);
        SpawnGroupData group = null;
        StringJoiner born = new StringJoiner(",", "[", "]");
        for (int rank = 0; rank < count; rank++) {
            Mob one = stood(kind, 0.0);
            one.getRandom().setSeed(~seed + rank);
            group = one.finalizeSpawn(level, peril, EntitySpawnReason.NATURAL, group);
            String mount = "";
            if (one.getVehicle() instanceof Chicken chicken) {
                mount = before.contains(chicken) ? "n" + before.indexOf(chicken) : "f " + chicken.getAttributeValue(Attributes.FOLLOW_RANGE) + " " + chicken.isLeftHanded() + " " + chicken.getAge();
                if (!chicken.isChickenJockey()) mount += "?";
            }
            born.add(told(one, mount));
        }
        long after = level.getRandom().nextLong();
        return "[" + seed + ",\"" + difficulty.getSerializedName() + "\",\"" + peril.getSpecialMultiplier() + "\"," + clock + "," + inhabited + ",\"" + moon + "\"," + decoys + "," + born + ",\"" + after + "\"]";
    }

    static String clicked(ServerPlayer player, long seed, String difficulty, long clock, long inhabited, boolean baby) {
        order("difficulty " + difficulty);
        order("time set " + clock);
        level.getChunkAt(HERE).setInhabitedTime(inhabited);
        for (Zombie one : zombies()) one.discard();
        Zombie parent = stood(EntityTypes.ZOMBIE, 0.0);
        parent.setBaby(baby);
        level.addFreshEntity(parent);
        level.getRandom().setSeed(seed);
        parent.getRandom().setSeed(seed);
        player.setItemInHand(InteractionHand.MAIN_HAND, new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse("minecraft:zombie_spawn_egg")), 5));
        String answer = String.valueOf(player.interactOn(parent, InteractionHand.MAIN_HAND, new Vec3(0.0, 1.0, 0.0)));
        long own = parent.getRandom().nextLong(), shared = level.getRandom().nextLong();
        StringJoiner born = new StringJoiner(",", "[", "]");
        for (Zombie one : zombies()) if (one != parent) born.add(told(one, one.position().equals(parent.position()) ? "" : "?"));
        float special = level.getCurrentDifficultyAt(HERE).getSpecialMultiplier();
        String line = "[" + seed + ",\"" + difficulty + "\",\"" + special + "\"," + clock + "," + inhabited + "," + baby + ",\"" + answer.split("[^A-Za-z]")[0] + "\"," + player.getMainHandItem().getCount() + "," + born + ",\"" + own + "\",\"" + shared + "\"]";
        for (Zombie one : zombies()) one.discard();
        return line;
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

    static String refused(ServerPlayer player, String difficulty, boolean onZombie) {
        order("difficulty hard");
        for (Zombie one : zombies()) one.discard();
        Zombie parent = stood(EntityTypes.ZOMBIE, 0.0);
        if (onZombie) level.addFreshEntity(parent);
        order("difficulty " + difficulty);
        level.getRandom().setSeed(SPREAD);
        parent.getRandom().setSeed(SPREAD);
        ItemStack egg = new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse("minecraft:zombie_spawn_egg")), 5);
        player.setItemInHand(InteractionHand.MAIN_HAND, egg);
        BlockHitResult hit = new BlockHitResult(new Vec3(8.5, -60.0, 8.5), Direction.UP, HERE.below(), false);
        Object answer = onZombie ? player.interactOn(parent, InteractionHand.MAIN_HAND, new Vec3(0.0, 1.0, 0.0)) : player.gameMode.useItemOn(player, level, egg, InteractionHand.MAIN_HAND, hit);
        int born = zombies().size() - (onZombie ? 1 : 0);
        String line = "[\"" + difficulty + "\"," + onZombie + ",\"" + String.valueOf(answer).split("[^A-Za-z]")[0] + "\"," + player.getMainHandItem().getCount() + "," + born
            + ",\"" + parent.getRandom().nextLong() + "\",\"" + level.getRandom().nextLong() + "\"]";
        for (Zombie one : zombies()) one.discard();
        return line;
    }

    static void feast(MonthDay day) throws Exception {
        for (String part : new String[] {"month", "day"}) {
            Field field = MonthDay.class.getDeclaredField(part);
            field.setAccessible(true);
            field.setInt(SpecialDates.HALLOWEEN, part.equals("month") ? day.getMonthValue() : day.getDayOfMonth());
        }
        if (!SpecialDates.isHalloween()) throw new IllegalStateException("pas la fete le " + SpecialDates.dayNow());
    }

    static void record(Path out, EntityType<? extends Mob> kind, int count) throws Exception {
        List<ServerPlayer> players = new ArrayList<>();
        on(() -> {
            server.tickRateManager().setFrozen(true);
            server.tickRateManager().tick();
            order("gamerule advance_time false");
            players.add(visitor(0, 8.5, 10.5));
            return null;
        });
        while (!on(() -> level.getChunkSource().isPositionTicking(players.get(0).chunkPosition().pack()))) Thread.sleep(200);
        Thread.sleep(1000);
        List<String> births = on(() -> {
            List<String> lines = new ArrayList<>();
            Difficulty[] steps = {Difficulty.HARD, Difficulty.HARD, Difficulty.HARD, Difficulty.NORMAL, Difficulty.EASY};
            long[] clocks = {3000000, 1512000, 600000, 3000000, 3000000};
            boolean ridden = kind == EntityTypes.SPIDER;
            for (int seed = 1; seed <= count; seed++) {
                int step = seed % steps.length;
                String line = birth(kind, seed * SPREAD, steps[step], clocks[step], 900000L * (seed % 7), seed % 4 * 0.25f, 1 + seed % 4, ridden ? 0 : seed % 3);
                if (!ridden || line.contains("bow")) lines.add(line);
            }
            for (Chicken one : chickens()) one.discard();
            return lines;
        });
        if (kind != EntityTypes.ZOMBIE || count < 1000) {
            Files.writeString(out, "{\"births\":[\n" + String.join(",\n", births) + "\n]}\n");
            return;
        }
        List<String> clicks = on(() -> {
            List<String> lines = new ArrayList<>();
            String[] levels = {"hard", "hard", "normal", "easy"};
            for (int seed = 1; seed <= 80; seed++) lines.add(clicked(players.get(0), seed * SPREAD, levels[seed % 4], seed % 3 == 0 ? 100000 : 3000000, 900000L * (seed % 5), seed % 10 == 0));
            return lines;
        });
        List<String> eggs = on(() -> {
            List<String> lines = new ArrayList<>();
            for (String difficulty : new String[] {"peaceful", "easy", "hard"}) for (boolean onZombie : new boolean[] {false, true}) lines.add(refused(players.get(0), difficulty, onZombie));
            return lines;
        });
        Files.writeString(out, "{\"births\":[\n" + String.join(",\n", births) + "\n],\"clicks\":[\n" + String.join(",\n", clicks) + "\n],\"eggs\":[\n" + String.join(",\n", eggs) + "\n]}\n");
    }

    public static void main(String[] args) throws Exception {
        Locale.setDefault(Locale.ROOT);
        Files.writeString(Path.of("eula.txt"), "eula=true\n");
        Files.writeString(Path.of("server.properties"), String.join("\n", "server-ip=127.0.0.1", "server-port=25999", "online-mode=false", "level-type=minecraft\\:flat",
            "max-tick-time=-1", "generate-structures=false", "level-seed=1", "view-distance=" + REACH, "simulation-distance=" + REACH, "pause-when-empty-seconds=0", "difficulty=normal", "spawn-monsters=false", ""));
        net.minecraft.server.Main.main(new String[] {"nogui"});
        server = running();
        while (server == null || !server.isReady()) {
            Thread.sleep(200);
            server = running();
        }
        level = server.overworld();
        try {
            System.out.println("fete : " + SpecialDates.HALLOWEEN + ", jour : " + SpecialDates.dayNow() + ", utc : " + MonthDay.now(java.time.ZoneOffset.UTC));
            boolean festive = args.length > 2 && args[2].equals("halloween");
            if (festive) feast(SpecialDates.dayNow());
            EntityType<? extends Mob> kind = args.length < 2 ? EntityTypes.ZOMBIE : args[1].equals("skeleton") ? EntityTypes.SKELETON : args[1].equals("spider") ? EntityTypes.SPIDER : EntityTypes.ZOMBIE;
            record(Path.of(args[0]), kind, festive ? 300 : kind == EntityTypes.SPIDER ? 12000 : 1000);
        } catch (Exception error) {
            error.printStackTrace();
        }
        Runtime.getRuntime().halt(0);
    }
}
