// Same C ABI as simulator/pc-solver/pc_solver_api.cpp, but the
// core::Factory and srs MoveGenerator are constructed ONCE and reused.
// Used only by the benchmark to compare the Rust Finder against a C++
// build that also reuses its factory/tables.
// Uses sfinder-cpp (Copyright (c) 2019 knewjade, MIT License; see
// LICENSE-sfinder-cpp in this crate).

#include <cstdint>
#include <vector>

#include "core/field.hpp"
#include "core/moves.hpp"
#include "core/piece.hpp"
#include "core/types.hpp"
#include "finder/perfect.hpp"

namespace {
constexpr int kMaxHeight = core::MAX_FIELD_HEIGHT;
constexpr int kOperationStride = 12;

bool benchIsValidPiece(const std::uint8_t piece) {
    return piece <= static_cast<std::uint8_t>(core::PieceType::O);
}

bool benchIsEmpty(const core::Field &field) {
    return field == core::Field{};
}

core::Factory &reusedFactory() {
    static const core::Factory factory = core::Factory::create();
    return const_cast<core::Factory &>(factory);
}

core::srs::MoveGenerator &reusedMoveGenerator() {
    static core::srs::MoveGenerator generator(reusedFactory());
    return generator;
}
} // namespace

extern "C" int sfinder_find_pc_reused(
        const std::uint16_t *rowsBottomUp,
        const int rowCount,
        const std::uint8_t *pieces,
        const int pieceCount,
        const int maxDepth,
        const int maxLines,
        const int holdEmpty,
        std::int32_t *outOperations,
        const int operationCapacity
) {
    if (!rowsBottomUp || !pieces || !outOperations || rowCount < 1 || rowCount > kMaxHeight ||
        pieceCount < 1 || maxDepth < 1 || maxDepth > pieceCount || maxLines < 1 || maxLines > kMaxHeight ||
        operationCapacity < maxDepth) {
        return -1;
    }

    core::Field field;
    for (int y = 0; y < rowCount; ++y) {
        const std::uint16_t row = rowsBottomUp[y];
        if ((row & ~static_cast<std::uint16_t>(0x03ff)) != 0) {
            return -1;
        }
        for (int x = 0; x < core::FIELD_WIDTH; ++x) {
            if ((row & (static_cast<std::uint16_t>(1) << x)) != 0) {
                field.setBlock(x, y);
            }
        }
    }

    std::vector<core::PieceType> sequence;
    sequence.reserve(pieceCount);
    for (int index = 0; index < pieceCount; ++index) {
        if (!benchIsValidPiece(pieces[index])) {
            return -1;
        }
        sequence.push_back(static_cast<core::PieceType>(pieces[index]));
    }

    auto &factory = reusedFactory();
    auto &moveGenerator = reusedMoveGenerator();
    auto perfectFinder = finder::PerfectFinder<core::srs::MoveGenerator>(factory, moveGenerator);
    const auto solution = perfectFinder.run(field, sequence, maxDepth, maxLines, holdEmpty != 0);
    if (solution.empty()) {
        return 0;
    }

    auto replay = field;
    int operationCount = 0;
    for (const auto &operation : solution) {
        if (operation.x < 0 || operation.y < 0) {
            break;
        }
        if (operationCount >= operationCapacity) {
            return -2;
        }

        const auto &blocks = factory.get(operation.pieceType, operation.rotateType);
        const int offset = operationCount * kOperationStride;
        outOperations[offset] = static_cast<std::int32_t>(operation.pieceType);
        outOperations[offset + 1] = static_cast<std::int32_t>(operation.rotateType);
        outOperations[offset + 2] = operation.x;
        outOperations[offset + 3] = operation.y;
        for (int cell = 0; cell < 4; ++cell) {
            outOperations[offset + 4 + cell * 2] = operation.x + blocks.points[cell].x;
            outOperations[offset + 5 + cell * 2] = operation.y + blocks.points[cell].y;
        }

        replay.put(blocks, operation.x, operation.y);
        replay.clearLine();
        ++operationCount;
    }

    if (operationCount != maxDepth || !benchIsEmpty(replay)) {
        return 0;
    }

    return operationCount;
}
