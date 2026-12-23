import com.mojang.authlib.GameProfile;
import io.netty.channel.ChannelFutureListener;
import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import java.util.StringJoiner;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;
import net.minecraft.core.particles.ParticleOptions;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ClientboundLevelParticlesPacket;
import net.minecraft.resources.Identifier;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.InteractionResult;
import net.minecraft.world.entity.AgeableMob;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.animal.Animal;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.phys.Vec3;

public class GestureProbe {
    static final int FIRST_ID = 1000000;
    static ServerLevel level;
    static ServerPlayer player;
    static List<String> seen = new ArrayList<>();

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
                if (value instanceof MinecraftServer server) return server;
            }
        }
        return null;
    }

    static ServerPlayer visitor(MinecraftServer server) {
        GameProfile profile = new GameProfile(new UUID(0, 7), "Sonde");
        ServerPlayer one = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
        Connection link = new Connection(PacketFlow.SERVERBOUND) {
            @Override
            public void send(Packet<?> packet, ChannelFutureListener listener, boolean flush) {
                note(packet);
            }
        };
        new ServerGamePacketListenerImpl(server, link, one, CommonListenerCookie.createInitial(profile, false));
        one.snapTo(12.5, 64.0, 0.5, 0.0f, 0.0f);
        level.addNewPlayer(one);
        return one;
    }

    static void note(Packet<?> packet) {
        if (!(packet instanceof ClientboundLevelParticlesPacket burst)) return;
        try {
            Class<?> type = ClientboundLevelParticlesPacket.class;
            ParticleOptions kind = (ParticleOptions) hidden(burst, type, "particle");
            seen.add(BuiltInRegistries.PARTICLE_TYPE.getKey(kind.getType()).getPath() + " " + hidden(burst, type, "x") + " " + hidden(burst, type, "y")
                + " " + hidden(burst, type, "z"));
        } catch (Exception error) {
            throw new IllegalStateException(error);
        }
    }

    static String state(Object source) throws Exception {
        return Long.toHexString(((AtomicLong) hidden(source, LegacyRandomSource.class, "seed")).get());
    }

    static ItemStack stack(String name, int count) {
        return new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse("minecraft:" + name)), count);
    }

    static String gesture(Animal one, String item) {
        ItemStack held = stack(item, 3);
        player.setItemInHand(InteractionHand.MAIN_HAND, held);
        InteractionResult result = one.interact(player, InteractionHand.MAIN_HAND, Vec3.ZERO);
        String left = Integer.toString(player.getMainHandItem().getCount());
        player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        return (result.consumesAction() ? "oui " : "non ") + left;
    }

    static String words(Object... parts) {
        StringJoiner words = new StringJoiner(" ");
        for (Object part : parts) words.add(String.valueOf(part));
        return words.toString();
    }

    static String quoted(List<String> lines) {
        StringJoiner out = new StringJoiner(",", "[", "]");
        for (String line : lines) out.add("\"" + line + "\"");
        return out.toString();
    }

    static String life(int rank, String kind, long seed, int age, int forced, int ticks, String... acts) throws Exception {
        Animal one = (Animal) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse("minecraft:" + kind)).create(level, EntitySpawnReason.COMMAND);
        one.setId(FIRST_ID + rank);
        one.snapTo(0.5, 64.0, 0.5, 0.0f, 0.0f);
        one.setYHeadRot(0.0f);
        one.setYBodyRot(0.0f);
        one.setOnGround(true);
        one.setAge(age);
        Field debt = AgeableMob.class.getDeclaredField("forcedAge");
        debt.setAccessible(true);
        debt.set(one, forced);
        one.getRandom().setSeed(seed);
        List<String> rows = new ArrayList<>();
        String[] before = {};
        for (int now = 0; now < ticks; now++) {
            seen.clear();
            List<String> done = new ArrayList<>();
            for (String act : acts) {
                String[] parts = act.split(" ");
                if (Integer.parseInt(parts[0]) != now) continue;
                if (parts[1].equals("broute")) one.ate();
                else if (parts[1].equals("loin")) one.setPos(-24.5, 64.0, 0.5);
                else if (parts[1].equals("oisif")) one.setNoActionTime(590);
                else if (parts[1].equals("meurt")) one.setHealth(0.0f);
                else done.add(gesture(one, parts[1]));
            }
            one.checkDespawn();
            one.tickCount++;
            one.tick();
            String[] row = words(state(one.getRandom()), one.getAge(), one.getForcedAge(), one.isAgeLocked() ? 1 : 0, one.isPersistenceRequired() ? 1 : 0,
                one.getInLoveTime(), one.getNoActionTime(), one.getX(), one.getY(), one.getZ()).split(" ");
            rows.add(changes(before, row) + "|" + String.join(",", done) + "|" + String.join(",", seen));
            before = row;
        }
        String line = "{\"kind\":\"" + kind + "\",\"id\":" + (FIRST_ID + rank) + ",\"seed\":" + seed + ",\"age\":" + age + ",\"forced\":" + forced
            + ",\"acts\":" + quoted(List.of(acts)) + ",\"ticks\":" + quoted(rows) + "}";
        one.discard();
        return line;
    }

    static String changes(String[] before, String[] row) {
        StringJoiner shown = new StringJoiner(" ");
        for (int rank = 0; rank < row.length; rank++) shown.add(rank < before.length && before[rank].equals(row[rank]) ? "." : row[rank]);
        return shown.toString().replaceAll("( \\.)+$", "");
    }

    static String food(String kind) {
        return switch (kind) {
            case "pig" -> "carrot";
            case "chicken" -> "wheat_seeds";
            default -> "wheat";
        };
    }

    static void record(Path out) throws Exception {
        List<String> lives = new ArrayList<>();
        Random seeds = new Random(26);
        for (String kind : new String[] {"cow", "pig", "sheep", "chicken"}) {
            String food = food(kind);
            String gold = "golden_dandelion";
            String[][] plays = {
                {"-7000", "0", "120", "0 " + food},
                {"-7000", "0", "80", "0 " + food, "10 " + food, "37 " + food, "44 " + food},
                {"-7000", "0", "80", "0 " + gold},
                {"-7000", "0", "90", "3 " + gold, "42 " + gold, "50 " + food},
                {"-7000", "0", "90", "3 " + gold, "43 " + gold, "50 " + food},
                {"-7000", "0", "90", "3 " + gold, "44 " + gold, "50 " + food},
                {"-7000", "0", "90", "0 " + food, "3 " + gold, "45 " + gold, "46 " + food, "50 " + food},
                {"-3", "480", "8"},
                {"-19", "480", "30", "0 " + food},
                {"-1200", "480", "8", "2 broute"},
                {"-1199", "480", "8", "0 broute"},
                {"-1201", "480", "8", "0 broute"},
                {"-1200", "0", "8", "0 broute"},
                {"-300", "0", "20", "0 " + gold, "2 broute"},
                {"-7000", "0", "130", "0 loin", "20 " + gold, "61 " + gold},
                {"-7000", "0", "40", "0 loin", "0 " + gold, "1 oisif"},
                {"-7000", "0", "40", "0 loin", "1 oisif"},
                {"0", "0", "20", "0 " + gold, "2 " + food, "4 " + food},
                {"0", "0", "10", "1 meurt", "2 " + food, "3 bucket", "4 shears", "5 red_dye", "6 saddle"},
                {"-7000", "0", "10", "1 meurt", "2 " + food, "3 " + gold, "4 red_dye"},
            };
            for (String[] play : plays) {
                String[] acts = java.util.Arrays.copyOfRange(play, 3, play.length);
                if (!kind.equals("sheep") && String.join(" ", acts).contains("broute")) continue;
                lives.add(life(lives.size(), kind, seeds.nextLong() >>> 16, Integer.parseInt(play[0]), Integer.parseInt(play[1]), Integer.parseInt(play[2]), acts));
            }
        }
        Files.writeString(out, "{\"lives\":[\n" + String.join(",\n", lives) + "\n]}\n");
    }

    public static void main(String[] args) throws Exception {
        Files.writeString(Path.of("eula.txt"), "eula=true\n");
        Files.writeString(Path.of("server.properties"), String.join("\n", "server-ip=127.0.0.1", "server-port=25999", "online-mode=false",
            "level-type=minecraft\\:flat", "max-tick-time=-1", "generate-structures=false",
            "generator-settings={\"layers\"\\:[{\"block\"\\:\"minecraft\\:air\",\"height\"\\:127},{\"block\"\\:\"minecraft\\:stone\",\"height\"\\:1}],\"biome\"\\:\"minecraft\\:the_void\"}", ""));
        net.minecraft.server.Main.main(new String[] {"nogui"});
        MinecraftServer server = running();
        while (server == null || !server.isReady()) {
            Thread.sleep(200);
            server = running();
        }
        ServerLevel overworld = server.overworld();
        level = overworld;
        server.executeBlocking(() -> {
            for (int x = -3; x <= 3; x++) for (int z = -3; z <= 3; z++) level.setChunkForced(x, z, true);
            for (int x = -3; x <= 3; x++) for (int z = -3; z <= 3; z++) level.getChunk(x, z);
            player = visitor(level.getServer());
            try {
                record(Path.of(args[0]));
            } catch (Exception error) {
                throw new IllegalStateException(error);
            }
        });
        Runtime.getRuntime().halt(0);
    }
}
