import java.io.PrintWriter;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import net.minecraft.SharedConstants;
import net.minecraft.core.HolderGetter;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.ResourceKey;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.FluidTags;
import net.minecraft.tags.TagKey;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.RandomSource;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntityEquipment;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.ai.attributes.AttributeMap;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.player.Inventory;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.enchantment.Enchantment;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.material.Fluid;
import net.minecraft.world.level.storage.loot.LootContext;
import net.minecraft.world.level.storage.loot.LootParams;
import net.minecraft.world.level.storage.loot.LootTable;
import net.minecraft.world.level.storage.loot.parameters.LootContextParamSets;
import net.minecraft.world.level.storage.loot.parameters.LootContextParams;
import net.minecraft.world.phys.Vec3;

public class MiningProbe {
    static final long FNV_OFFSET = 0xcbf29ce484222325L;
    static final long FNV_PRIME = 0x100000001b3L;
    static final long LOOT_SEED = 26L;
    static final int LOOT_ROLLS = 500;

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository packs = ServerPacksSource.createVanillaTrustedRepository();
        packs.reload();
        packs.setSelected(List.of("vanilla"));
        MultiPackResourceManager resources = new MultiPackResourceManager(PackType.SERVER_DATA, packs.openAllSelected());
        TagLoader.loadTagsForExistingRegistries(resources, RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY))
                .forEach(p -> p.apply());
        HolderLookup.Provider world = VanillaRegistries.createWorldLookup();
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(world).forEach(p -> p.apply());
        Path folder = Path.of(args[0]);
        try (PrintWriter out = open(folder.resolve("outils.tsv"))) {
            tools(out);
        }
        HolderLookup.Provider data = VanillaRegistries.createReloadableLookup(world);
        try (PrintWriter out = open(folder.resolve("butin.tsv"))) {
            loot(out, data, new ItemStack[]{ItemStack.EMPTY, new ItemStack(Items.SHEARS), new ItemStack(Items.IRON_PICKAXE)});
        }
        enchantments = world.lookupOrThrow(Registries.ENCHANTMENT);
        try (PrintWriter out = open(folder.resolve("butin-enchante.tsv"))) {
            ItemStack both = enchanted(Items.IRON_PICKAXE, Enchantments.SILK_TOUCH, 1);
            both.enchant(enchantments.getOrThrow(Enchantments.FORTUNE), 3);
            loot(out, data, new ItemStack[]{enchanted(Items.IRON_PICKAXE, Enchantments.SILK_TOUCH, 1),
                    enchanted(Items.IRON_PICKAXE, Enchantments.FORTUNE, 1), enchanted(Items.IRON_PICKAXE, Enchantments.FORTUNE, 2),
                    enchanted(Items.IRON_PICKAXE, Enchantments.FORTUNE, 3), enchanted(Items.IRON_PICKAXE, Enchantments.FORTUNE, 7), both});
        }
        try (PrintWriter out = open(folder.resolve("vitesse.tsv"))) {
            speeds(out);
        }
    }

    static HolderLookup.RegistryLookup<Enchantment> enchantments;

    static ItemStack enchanted(Item item, ResourceKey<Enchantment> key, int level) {
        ItemStack stack = new ItemStack(item);
        if (level > 0) stack.enchant(enchantments.getOrThrow(key), level);
        return stack;
    }

    static class Miner extends Player {
        boolean wet;
        boolean ground;

        Miner() {
            super(null, null);
        }

        @Override
        public GameType gameMode() {
            return GameType.SURVIVAL;
        }

        @Override
        public boolean isEyeInFluid(TagKey<Fluid> fluid) {
            return wet && fluid == FluidTags.WATER;
        }

        @Override
        public boolean onGround() {
            return ground;
        }
    }

    static sun.misc.Unsafe unsafe() throws Exception {
        Field unsafe = sun.misc.Unsafe.class.getDeclaredField("theUnsafe");
        unsafe.setAccessible(true);
        return (sun.misc.Unsafe) unsafe.get(null);
    }

    static void put(Object target, Class<?> owner, String field, Object value) throws Exception {
        sun.misc.Unsafe unsafe = unsafe();
        unsafe.putObject(target, unsafe.objectFieldOffset(owner.getDeclaredField(field)), value);
    }

    static Miner miner(ItemStack tool, ItemStack helmet, boolean wet, boolean ground) throws Exception {
        Miner miner = (Miner) unsafe().allocateInstance(Miner.class);
        put(miner, LivingEntity.class, "attributes", new AttributeMap(Player.createAttributes().build()));
        put(miner, LivingEntity.class, "activeEffects", new java.util.HashMap<>());
        Inventory inventory = new Inventory(miner, new EntityEquipment());
        put(miner, Player.class, "inventory", inventory);
        inventory.setSelectedItem(tool);
        tool.forEachModifier(EquipmentSlot.MAINHAND, (attribute, modifier) -> miner.getAttribute(attribute).addTransientModifier(modifier));
        helmet.forEachModifier(EquipmentSlot.HEAD, (attribute, modifier) -> miner.getAttribute(attribute).addTransientModifier(modifier));
        miner.wet = wet;
        miner.ground = ground;
        return miner;
    }

    static void speeds(PrintWriter out) throws Exception {
        for (Item item : List.of(Items.STICK, Items.IRON_PICKAXE, Items.GOLDEN_SHOVEL, Items.DIAMOND_AXE, Items.SHEARS)) {
            for (int efficiency : new int[]{0, 1, 3, 5}) for (int affinity = 0; affinity < 2; affinity++) for (int stance = 0; stance < 4; stance++) {
                Miner miner = miner(enchanted(item, Enchantments.EFFICIENCY, efficiency),
                        enchanted(Items.IRON_HELMET, Enchantments.AQUA_AFFINITY, affinity), stance >= 2, stance % 2 == 0);
                long hash = FNV_OFFSET;
                for (BlockState state : Block.BLOCK_STATE_REGISTRY) {
                    int bits = Float.floatToIntBits(state.getDestroyProgress(miner, null, null));
                    for (int k = 0; k < 4; k++) hash = (hash ^ ((bits >>> (8 * k)) & 0xff)) * FNV_PRIME;
                }
                out.print(BuiltInRegistries.ITEM.getKey(item) + "\t" + efficiency + "\t" + affinity + "\t"
                        + (miner.wet ? "eau" : "air") + "\t" + (miner.onGround() ? "sol" : "vol") + "\t" + String.format("%016x", hash) + "\n");
            }
        }
    }

    static PrintWriter open(Path path) throws Exception {
        return new PrintWriter(Files.newBufferedWriter(path, StandardCharsets.UTF_8));
    }

    static void tools(PrintWriter out) {
        List<ItemStack> stacks = new ArrayList<>();
        stacks.add(ItemStack.EMPTY);
        for (Item item : BuiltInRegistries.ITEM) {
            if (item.getDefaultInstance().has(DataComponents.TOOL)) stacks.add(new ItemStack(item));
        }
        for (ItemStack stack : stacks) {
            long hash = FNV_OFFSET;
            for (BlockState state : Block.BLOCK_STATE_REGISTRY) {
                int bits = Float.floatToIntBits(stack.getDestroySpeed(state));
                boolean correct = !state.requiresCorrectToolForDrops() || stack.isCorrectToolForDrops(state);
                for (int k = 0; k < 4; k++) hash = (hash ^ ((bits >>> (8 * k)) & 0xff)) * FNV_PRIME;
                hash = (hash ^ (correct ? 1 : 0)) * FNV_PRIME;
            }
            Item item = stack.isEmpty() ? Items.AIR : stack.getItem();
            out.print(BuiltInRegistries.ITEM.getKey(item) + "\t" + String.format("%016x", hash) + "\n");
        }
    }

    static void loot(PrintWriter out, HolderLookup.Provider data, ItemStack[] tools) throws Exception {
        Constructor<?> context = LootContext.class.getDeclaredConstructors()[0];
        context.setAccessible(true);
        Entity breaker = (Entity) unsafe().allocateInstance(ItemEntity.class);
        HolderLookup.RegistryLookup<LootTable> tables = data.lookupOrThrow(Registries.LOOT_TABLE);
        for (Block block : BuiltInRegistries.BLOCK) {
            var key = block.getLootTable();
            if (key.isEmpty()) continue;
            LootTable table = tables.getOrThrow(key.get()).value();
            Map<String, String> rows = new LinkedHashMap<>();
            for (int t = 0; t < tools.length; t++) {
                String current = null;
                int first = 0;
                int last = 0;
                for (BlockState state : block.getStateDefinition().getPossibleStates()) {
                    String drops = sample(context, data, table, state, tools[t], breaker);
                    if (current != null && !drops.equals(current)) {
                        rows.merge(first + "\t" + last + "\t" + current, "" + t, String::concat);
                        current = null;
                    }
                    last = Block.getId(state);
                    if (current == null) first = last;
                    current = drops;
                }
                rows.merge(first + "\t" + last + "\t" + current, "" + t, String::concat);
            }
            for (var row : rows.entrySet()) {
                out.print(BuiltInRegistries.BLOCK.getKey(block).getPath() + "\t" + row.getValue() + "\t" + row.getKey() + "\n");
            }
        }
    }

    static String sample(Constructor<?> context, HolderGetter.Provider data, LootTable table, BlockState state,
            ItemStack tool, Entity breaker) throws Exception {
        LootParams params = new LootParams.Builder(null)
                .withParameter(LootContextParams.ORIGIN, Vec3.ZERO)
                .withParameter(LootContextParams.BLOCK_STATE, state)
                .withParameter(LootContextParams.TOOL, tool)
                .withParameter(LootContextParams.THIS_ENTITY, breaker)
                .create(LootContextParamSets.BLOCK);
        RandomSource random = new XoroshiroRandomSource(LOOT_SEED);
        Map<String, int[]> seen = new TreeMap<>();
        try {
            for (int i = 0; i < LOOT_ROLLS; i++) {
                Map<String, Integer> roll = new TreeMap<>();
                table.getRandomItemsRaw((LootContext) context.newInstance(params, random, data), stack -> {
                    String name = BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath();
                    if (!stack.isEmpty()) roll.merge(name, stack.getCount(), Integer::sum);
                });
                for (var drop : roll.entrySet()) {
                    int[] totals = seen.computeIfAbsent(drop.getKey(), k -> new int[2]);
                    totals[0]++;
                    totals[1] += drop.getValue();
                }
            }
        } catch (NullPointerException e) {
            return "monde requis";
        }
        List<String> drops = new ArrayList<>();
        seen.forEach((name, totals) -> drops.add(name + " " + totals[0] + " " + totals[1]));
        return String.join(",", drops);
    }
}
