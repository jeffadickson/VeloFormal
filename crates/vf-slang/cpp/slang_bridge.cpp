#include "slang_bridge.h"

#include <cstdlib>
#include <cstring>
#include <functional>
#include <iostream>
#include <memory>
#include <sstream>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "slang/ast/ASTContext.h"
#include "slang/ast/Compilation.h"
#include "slang/ast/EvalContext.h"
#include "slang/ast/Expression.h"
#include "slang/ast/Statement.h"
#include "slang/ast/SystemSubroutine.h"
#include "slang/ast/TimingControl.h"
#include "slang/ast/expressions/AssertionExpr.h"
#include "slang/ast/expressions/AssignmentExpressions.h"
#include "slang/ast/expressions/CallExpression.h"
#include "slang/ast/expressions/ConversionExpression.h"
#include "slang/ast/expressions/LiteralExpressions.h"
#include "slang/ast/expressions/MiscExpressions.h"
#include "slang/ast/expressions/OperatorExpressions.h"
#include "slang/ast/expressions/SelectExpressions.h"
#include "slang/ast/statements/ConditionalStatements.h"
#include "slang/ast/statements/LoopStatements.h"
#include "slang/ast/statements/MiscStatements.h"
#include "slang/ast/symbols/AttributeSymbol.h"
#include "slang/ast/symbols/BlockSymbols.h"
#include "slang/ast/symbols/CompilationUnitSymbols.h"
#include "slang/ast/symbols/InstanceSymbols.h"
#include "slang/ast/symbols/MemberSymbols.h"
#include "slang/ast/symbols/PortSymbols.h"
#include "slang/ast/symbols/SubroutineSymbols.h"
#include "slang/ast/symbols/VariableSymbols.h"
#include "slang/ast/types/AllTypes.h"
#include "slang/diagnostics/TextDiagnosticClient.h"
#include "slang/driver/Driver.h"
#include "slang/numeric/SVInt.h"
#include "slang/syntax/AllSyntax.h"
#include "slang/syntax/SyntaxTree.h"
#include "slang/text/Json.h"
#include "slang/text/SourceManager.h"

using namespace slang;
using namespace slang::syntax;
using namespace slang::ast;

namespace {

char* dupString(std::string_view sv) {
    char* out = static_cast<char*>(std::malloc(sv.size() + 1));
    if (!out)
        return nullptr;
    std::memcpy(out, sv.data(), sv.size());
    out[sv.size()] = '\0';
    return out;
}

// Yosys formal system functions: $initstate, $anyseq, $anyconst, $allseq, $allconst.
class FormalValueSubroutine final : public SystemSubroutine {
public:
    bool isBit;
    FormalValueSubroutine(const std::string& name, bool isBit) :
        SystemSubroutine(name, SubroutineKind::Function), isBit(isBit) {}

    const Type& checkArguments(const ASTContext& context, const Args& args, SourceRange range,
                               const Expression*) const override {
        auto& comp = context.getCompilation();
        if (!args.empty()) {
            return comp.getErrorType();
        }
        if (isBit)
            return comp.getLogicType();
        return comp.getIntType();
    }

    ConstantValue eval(EvalContext&, const Args&, SourceRange,
                       const CallExpression::SystemCallInfo&) const override {
        return nullptr;
    }
};

std::string svIntToBinary(const SVInt& val, uint32_t width) {
    std::string bits;
    bits.reserve(width);
    for (int32_t i = static_cast<int32_t>(width) - 1; i >= 0; --i) {
        auto b = val[i];
        bits.push_back(b.value == 1 ? '1' : '0');
    }
    return bits;
}

/// Returns MSB-first mask of known bits ('1' = 0/1, '0' = x/z) for casez/casex wildcards.
std::string svIntToMask(const SVInt& val, uint32_t width, bool maskX) {
    std::string mask;
    mask.reserve(width);
    for (int32_t i = static_cast<int32_t>(width) - 1; i >= 0; --i) {
        auto b = val[i];
        bool isDontCare = (b.value == logic_t::Z_VALUE) || (maskX && b.value == logic_t::X_VALUE);
        mask.push_back(isDontCare ? '0' : '1');
    }
    return mask;
}

class ElaboratedEmitter {
public:
    Compilation& comp;
    const SourceManager& sm;
    JsonWriter& jw;
    std::unordered_map<const Symbol*, std::string> symNames;
    std::vector<std::string> errors;
    const Expression* curAssignLhs = nullptr;
    const Scope* curScope = nullptr;

    ElaboratedEmitter(Compilation& comp, const SourceManager& sm, JsonWriter& jw) :
        comp(comp), sm(sm), jw(jw) {}

    std::string formatLoc(SourceRange range) const {
        if (!range.start())
            return "";
        auto loc = range.start();
        auto file = sm.getFileName(loc);
        auto line = sm.getLineNumber(loc);
        auto col = sm.getColumnNumber(loc);
        return std::string(file) + ":" + std::to_string(line) + ":" + std::to_string(col);
    }

    std::string qualify(const std::string& prefix, std::string_view name) const {
        if (prefix.empty())
            return std::string(name);
        return prefix + "." + std::string(name);
    }

    void collectSymbols(const InstanceSymbol& inst, const std::string& prefix, bool isTop) {
        // First map ports so we know directions for top-level signals.
        std::unordered_map<const Symbol*, std::string> portDir;
        for (auto* portSym : inst.body.getPortList()) {
            if (auto* ps = portSym->as_if<PortSymbol>()) {
                if (ps->internalSymbol) {
                    std::string dir = "wire";
                    if (isTop) {
                        switch (ps->direction) {
                            case ArgumentDirection::In: dir = "input"; break;
                            case ArgumentDirection::Out: dir = "output"; break;
                            case ArgumentDirection::InOut: dir = "inout"; break;
                            default: dir = "wire"; break;
                        }
                    }
                    portDir[ps->internalSymbol] = dir;
                }
            }
        }

        collectScopeSymbols(inst.body, prefix, portDir);
    }

    void collectScopeSymbols(const Scope& scope, const std::string& prefix,
                             const std::unordered_map<const Symbol*, std::string>& portDir) {
        for (auto& member : scope.members()) {
            switch (member.kind) {
                case SymbolKind::Variable:
                case SymbolKind::Net: {
                    auto& vs = member.as<ValueSymbol>();
                    auto fullName = qualify(prefix, vs.name);
                    symNames[&vs] = fullName;
                    auto& ty = vs.getType().getCanonicalType();
                    if (ty.isIntegral()) {
                        auto it = portDir.find(&vs);
                        std::string dir = (it != portDir.end()) ? it->second : "wire";
                        bool isNet = (member.kind == SymbolKind::Net);
                        const Expression* init = vs.getInitializer();
                        if (isNet && init) {
                            portInputAssigns.emplace_back(fullName, init);
                            init = nullptr;
                        }
                        std::vector<std::string> attrs;
                        for (auto* attr : comp.getAttributes(vs)) {
                            attrs.emplace_back(attr->name);
                        }
                        signals.push_back(SignalInfo{
                            fullName,
                            static_cast<uint32_t>(ty.getBitWidth()),
                            ty.isSigned(),
                            dir,
                            init,
                            &vs,
                            std::move(attrs),
                            isNet,
                        });
                    }
                    else if (ty.isUnpackedArray()) {
                        const Type* cur = &ty;
                        std::vector<ConstantRange> dims;
                        while (cur && cur->isUnpackedArray()) {
                            dims.push_back(cur->getFixedRange());
                            auto* elem = cur->getArrayElementType();
                            cur = elem ? &elem->getCanonicalType() : nullptr;
                        }
                        if (cur && cur->isIntegral() && !dims.empty()) {
                            uint64_t totalDepth = 1;
                            for (const auto& d : dims) {
                                totalDepth *= static_cast<uint64_t>(d.width());
                            }
                            int32_t lowIdx = (dims.size() == 1) ? dims[0].lower() : 0;
                            memories.push_back(MemInfo{
                                fullName,
                                static_cast<uint32_t>(cur->getBitWidth()),
                                static_cast<uint32_t>(totalDepth),
                                lowIdx,
                                &vs,
                            });
                        }
                    }
                    break;
                }
                case SymbolKind::GenerateBlock: {
                    auto& gb = member.as<GenerateBlockSymbol>();
                    if (!gb.isUninstantiated) {
                        std::string subPrefix = gb.name.empty() ? prefix : qualify(prefix, gb.name);
                        collectScopeSymbols(gb, subPrefix, portDir);
                    }
                    break;
                }
                case SymbolKind::GenerateBlockArray: {
                    auto& gba = member.as<GenerateBlockArraySymbol>();
                    for (auto* entry : gba.entries) {
                        if (!entry->isUninstantiated) {
                            std::string idx = entry->arrayIndex ? entry->arrayIndex->toString(LiteralBase::Decimal, false) : "0";
                            std::string subPrefix = qualify(prefix, std::string(gba.name) + "[" + idx + "]");
                            collectScopeSymbols(*entry, subPrefix, portDir);
                        }
                    }
                    break;
                }
                case SymbolKind::Instance: {
                    auto& sub = member.as<InstanceSymbol>();
                    std::string subPrefix = qualify(prefix, sub.name);
                    collectSymbols(sub, subPrefix, false);
                    break;
                }
                case SymbolKind::InstanceArray: {
                    auto& arr = member.as<InstanceArraySymbol>();
                    collectInstanceArraySymbols(arr, prefix);
                    break;
                }
                default:
                    break;
            }
        }
    }

    void collectInstanceArraySymbols(const InstanceArraySymbol& arr, const std::string& prefix) {
        size_t idx = 0;
        for (auto* elem : arr.elements) {
            std::string subPrefix = qualify(prefix, std::string(arr.name) + "[" + std::to_string(idx) + "]");
            if (auto* sub = elem->as_if<InstanceSymbol>()) {
                collectSymbols(*sub, subPrefix, false);
            } else if (auto* nested = elem->as_if<InstanceArraySymbol>()) {
                collectInstanceArraySymbols(*nested, subPrefix);
            }
            ++idx;
        }
    }

    struct SignalInfo {
        std::string name;
        uint32_t width;
        bool isSigned;
        std::string direction;
        const Expression* initializer;
        const ValueSymbol* sym;
        std::vector<std::string> attrs;
        bool isNet;
    };

    struct MemInfo {
        std::string name;
        uint32_t dataWidth;
        uint32_t depth;
        int32_t loIndex;
        const ValueSymbol* sym;
    };

    struct AssignInfo {
        const Expression* lhs;
        const Expression* rhs;
        std::string loc;
    };

    struct ProcInfo {
        const ProceduralBlockSymbol* sym;
    };

    std::vector<SignalInfo> signals;
    std::vector<MemInfo> memories;
    std::vector<AssignInfo> continuousAssigns;
    std::vector<std::pair<std::string, const Expression*>> portInputAssigns;
    std::vector<std::pair<const Expression*, std::string>> portOutputAssigns;
    std::vector<ProcInfo> procedures;

    void collectBehavior(const InstanceSymbol& inst) {
        collectScopeBehavior(inst.body);
    }

    void collectSubInstanceBehavior(const InstanceSymbol& sub) {
        // Connect sub-instance ports to parent signals via continuous assignments.
        for (auto* conn : sub.getPortConnections()) {
            auto* ps = conn->port.as_if<PortSymbol>();
            if (!ps || !ps->internalSymbol)
                continue;
            auto it = symNames.find(ps->internalSymbol);
            if (it == symNames.end())
                continue;
            auto* extExpr = conn->getExpression();
            if (!extExpr)
                continue;
            // Unpacked array ports (e.g. lowRISC/ibex ic_tag_rdata_i [IC_NUM_WAYS]) are lowered
            // as memories, not scalar signals: alias the submodule symbol to the parent memory.
            if (auto* vs = ps->internalSymbol->as_if<ValueSymbol>()) {
                if (!vs->getType().getCanonicalType().isIntegral()) {
                    const Expression* targetExpr = extExpr;
                    if (auto* ae = extExpr->as_if<AssignmentExpression>()) {
                        targetExpr = &ae->left();
                    }
                    if (auto* nv = targetExpr->as_if<NamedValueExpression>()) {
                        auto pit = symNames.find(&nv->symbol);
                        if (pit != symNames.end()) {
                            symNames[ps->internalSymbol] = pit->second;
                        }
                    }
                    continue;
                }
            }
            if (ps->direction == ArgumentDirection::In) {
                portInputAssigns.emplace_back(it->second, extExpr);
            }
            else if (ps->direction == ArgumentDirection::Out) {
                if (auto* ae = extExpr->as_if<AssignmentExpression>()) {
                    portOutputAssigns.emplace_back(&ae->left(), it->second);
                }
                else {
                    portOutputAssigns.emplace_back(extExpr, it->second);
                }
            }
            else if (ps->direction == ArgumentDirection::InOut || ps->direction == ArgumentDirection::Ref) {
                if (auto* ae = extExpr->as_if<AssignmentExpression>()) {
                    portInputAssigns.emplace_back(it->second, &ae->right());
                    portOutputAssigns.emplace_back(&ae->left(), it->second);
                } else {
                    portInputAssigns.emplace_back(it->second, extExpr);
                }
            }
        }
        collectBehavior(sub);
    }

    void collectInstanceArrayBehavior(const InstanceArraySymbol& arr) {
        for (auto* elem : arr.elements) {
            if (auto* sub = elem->as_if<InstanceSymbol>()) {
                collectSubInstanceBehavior(*sub);
            } else if (auto* nested = elem->as_if<InstanceArraySymbol>()) {
                collectInstanceArrayBehavior(*nested);
            }
        }
    }

    void collectScopeBehavior(const Scope& scope) {
        for (auto& member : scope.members()) {
            switch (member.kind) {
                case SymbolKind::ContinuousAssign: {
                    auto& ca = member.as<ContinuousAssignSymbol>();
                    auto& expr = ca.getAssignment();
                    if (auto* assign = expr.as_if<AssignmentExpression>()) {
                        if (!assign->left().type->getCanonicalType().isIntegral()) {
                            // Whole unpacked-array continuous assign (e.g. ibex_if_stage
                            // `assign unused_tag_ram_input = ic_tag_rdata_i;`): alias if simple ref.
                            if (auto* lnv = assign->left().as_if<NamedValueExpression>()) {
                                if (auto* rnv = assign->right().as_if<NamedValueExpression>()) {
                                    auto rit = symNames.find(&rnv->symbol);
                                    if (rit != symNames.end()) {
                                        symNames[&lnv->symbol] = rit->second;
                                    }
                                }
                            }
                            break;
                        }
                        continuousAssigns.push_back(AssignInfo{
                            &assign->left(),
                            &assign->right(),
                            formatLoc(assign->sourceRange),
                        });
                    }
                    break;
                }
                case SymbolKind::ProceduralBlock: {
                    procedures.push_back(ProcInfo{&member.as<ProceduralBlockSymbol>()});
                    break;
                }
                case SymbolKind::GenerateBlock: {
                    auto& gb = member.as<GenerateBlockSymbol>();
                    if (!gb.isUninstantiated)
                        collectScopeBehavior(gb);
                    break;
                }
                case SymbolKind::GenerateBlockArray: {
                    auto& gba = member.as<GenerateBlockArraySymbol>();
                    for (auto* entry : gba.entries) {
                        if (!entry->isUninstantiated)
                            collectScopeBehavior(*entry);
                    }
                    break;
                }
                case SymbolKind::Instance: {
                    collectSubInstanceBehavior(member.as<InstanceSymbol>());
                    break;
                }
                case SymbolKind::InstanceArray: {
                    collectInstanceArrayBehavior(member.as<InstanceArraySymbol>());
                    break;
                }
                default:
                    break;
            }
        }
    }

    void emitDesign(const InstanceSymbol& top) {
        collectSymbols(top, "", true);
        collectBehavior(top);

        jw.startObject();
        jw.writeProperty("module");
        jw.writeValue(top.name);

        jw.writeProperty("signals");
        jw.startArray();
        for (auto& s : signals) {
            jw.startObject();
            jw.writeProperty("name"); jw.writeValue(s.name);
            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(s.width));
            jw.writeProperty("signed"); jw.writeValue(s.isSigned);
            jw.writeProperty("direction"); jw.writeValue(s.direction);
            jw.writeProperty("is_net"); jw.writeValue(s.isNet);
            if (s.initializer) {
                jw.writeProperty("init");
                emitExpr(*s.initializer);
            }
            if (!s.attrs.empty()) {
                jw.writeProperty("attrs");
                jw.startArray();
                for (auto& a : s.attrs)
                    jw.writeValue(a);
                jw.endArray();
            }
            jw.endObject();
        }
        jw.endArray();

        jw.writeProperty("memories");
        jw.startArray();
        for (auto& m : memories) {
            jw.startObject();
            jw.writeProperty("name"); jw.writeValue(m.name);
            jw.writeProperty("data_width"); jw.writeValue(static_cast<uint64_t>(m.dataWidth));
            jw.writeProperty("depth"); jw.writeValue(static_cast<uint64_t>(m.depth));
            jw.writeProperty("lo_index"); jw.writeValue(static_cast<int64_t>(m.loIndex));
            jw.endObject();
        }
        jw.endArray();

        jw.writeProperty("assigns");
        jw.startArray();
        for (auto& a : continuousAssigns) {
            jw.startObject();
            jw.writeProperty("lhs"); emitExpr(*a.lhs);
            jw.writeProperty("rhs"); emitExpr(*a.rhs);
            jw.writeProperty("loc"); jw.writeValue(a.loc);
            jw.endObject();
        }
        for (auto& [internalName, extExpr] : portInputAssigns) {
            jw.startObject();
            jw.writeProperty("lhs");
            jw.startObject();
            jw.writeProperty("kind"); jw.writeValue(std::string_view("ref"));
            jw.writeProperty("name"); jw.writeValue(internalName);
            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(extExpr->type->getBitWidth()));
            jw.writeProperty("signed"); jw.writeValue(extExpr->type->isSigned());
            jw.endObject();
            jw.writeProperty("rhs"); emitExpr(*extExpr);
            jw.writeProperty("loc"); jw.writeValue(std::string_view(""));
            jw.endObject();
        }
        for (auto& [extLhs, internalName] : portOutputAssigns) {
            jw.startObject();
            jw.writeProperty("lhs"); emitExpr(*extLhs);
            jw.writeProperty("rhs");
            jw.startObject();
            jw.writeProperty("kind"); jw.writeValue(std::string_view("ref"));
            jw.writeProperty("name"); jw.writeValue(internalName);
            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(extLhs->type->getBitWidth()));
            jw.writeProperty("signed"); jw.writeValue(extLhs->type->isSigned());
            jw.endObject();
            jw.writeProperty("loc"); jw.writeValue(std::string_view(""));
            jw.endObject();
        }
        jw.endArray();

        jw.writeProperty("processes");
        jw.startArray();
        for (auto& p : procedures) {
            jw.startObject();
            std::string pkind = "always";
            switch (p.sym->procedureKind) {
                case ProceduralBlockKind::Initial: pkind = "initial"; break;
                case ProceduralBlockKind::Always: pkind = "always"; break;
                case ProceduralBlockKind::AlwaysComb: pkind = "always_comb"; break;
                case ProceduralBlockKind::AlwaysFF: pkind = "always_ff"; break;
                case ProceduralBlockKind::AlwaysLatch: pkind = "always_latch"; break;
                case ProceduralBlockKind::Final: pkind = "final"; break;
            }
            jw.writeProperty("kind"); jw.writeValue(pkind);
            jw.writeProperty("body");
            const Scope* prevScope = curScope;
            curScope = p.sym->getParentScope();
            emitStmt(p.sym->getBody());
            curScope = prevScope;
            jw.endObject();
        }
        jw.endArray();

        jw.endObject();
    }

    void emitTiming(const TimingControl& tc) {
        jw.startObject();
        switch (tc.kind) {
            case TimingControlKind::ImplicitEvent:
                jw.writeProperty("kind"); jw.writeValue(std::string_view("implicit"));
                break;
            case TimingControlKind::SignalEvent: {
                auto& se = tc.as<SignalEventControl>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("signal_event"));
                std::string edge = "none";
                switch (se.edge) {
                    case EdgeKind::PosEdge: edge = "posedge"; break;
                    case EdgeKind::NegEdge: edge = "negedge"; break;
                    case EdgeKind::BothEdges: edge = "edge"; break;
                    default: edge = "none"; break;
                }
                jw.writeProperty("edge"); jw.writeValue(edge);
                jw.writeProperty("expr"); emitExpr(se.expr);
                break;
            }
            case TimingControlKind::EventList: {
                auto& el = tc.as<EventListControl>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("event_list"));
                jw.writeProperty("events");
                jw.startArray();
                for (auto* ev : el.events)
                    emitTiming(*ev);
                jw.endArray();
                break;
            }
            default:
                jw.writeProperty("kind"); jw.writeValue(std::string_view("other"));
                break;
        }
        jw.endObject();
    }

    void emitRepetition(const SequenceRepetition& rep) {
        jw.startObject();
        std::string rk = "consecutive";
        if (rep.kind == SequenceRepetition::Nonconsecutive) rk = "nonconsecutive";
        else if (rep.kind == SequenceRepetition::GoTo) rk = "goto";
        jw.writeProperty("kind"); jw.writeValue(rk);
        jw.writeProperty("min"); jw.writeValue(static_cast<uint64_t>(rep.range.min));
        if (rep.range.max.has_value()) {
            jw.writeProperty("max"); jw.writeValue(static_cast<uint64_t>(*rep.range.max));
        }
        jw.endObject();
    }

    static bool hasExplicitClocking(const AssertionExpr& ae) {
        switch (ae.kind) {
            case AssertionExprKind::Clocking:
                return true;
            case AssertionExprKind::DisableIff:
                return hasExplicitClocking(ae.as<DisableIffAssertionExpr>().expr);
            case AssertionExprKind::StrongWeak:
                return hasExplicitClocking(ae.as<StrongWeakAssertionExpr>().expr);
            case AssertionExprKind::FirstMatch:
                return hasExplicitClocking(ae.as<FirstMatchAssertionExpr>().seq);
            case AssertionExprKind::SequenceWithMatch:
                return hasExplicitClocking(ae.as<SequenceWithMatchExpr>().expr);
            case AssertionExprKind::Unary:
                return hasExplicitClocking(ae.as<UnaryAssertionExpr>().expr);
            case AssertionExprKind::Binary: {
                auto& b = ae.as<BinaryAssertionExpr>();
                return hasExplicitClocking(b.left) || hasExplicitClocking(b.right);
            }
            case AssertionExprKind::Conditional: {
                auto& ca = ae.as<ConditionalAssertionExpr>();
                return hasExplicitClocking(ca.ifExpr) ||
                       (ca.elseExpr && hasExplicitClocking(*ca.elseExpr));
            }
            case AssertionExprKind::Simple: {
                auto& s = ae.as<SimpleAssertionExpr>();
                if (auto* inst = s.expr.as_if<AssertionInstanceExpression>())
                    return hasExplicitClocking(inst->body);
                return false;
            }
            default:
                return false;
        }
    }

    static bool hasExplicitDisable(const AssertionExpr& ae) {
        switch (ae.kind) {
            case AssertionExprKind::DisableIff:
                return true;
            case AssertionExprKind::Clocking:
                return hasExplicitDisable(ae.as<ClockingAssertionExpr>().expr);
            case AssertionExprKind::StrongWeak:
                return hasExplicitDisable(ae.as<StrongWeakAssertionExpr>().expr);
            case AssertionExprKind::FirstMatch:
                return hasExplicitDisable(ae.as<FirstMatchAssertionExpr>().seq);
            case AssertionExprKind::SequenceWithMatch:
                return hasExplicitDisable(ae.as<SequenceWithMatchExpr>().expr);
            case AssertionExprKind::Unary:
                return hasExplicitDisable(ae.as<UnaryAssertionExpr>().expr);
            case AssertionExprKind::Binary: {
                auto& b = ae.as<BinaryAssertionExpr>();
                return hasExplicitDisable(b.left) || hasExplicitDisable(b.right);
            }
            case AssertionExprKind::Conditional: {
                auto& ca = ae.as<ConditionalAssertionExpr>();
                return hasExplicitDisable(ca.ifExpr) ||
                       (ca.elseExpr && hasExplicitDisable(*ca.elseExpr));
            }
            case AssertionExprKind::Simple: {
                auto& s = ae.as<SimpleAssertionExpr>();
                if (auto* inst = s.expr.as_if<AssertionInstanceExpression>())
                    return hasExplicitDisable(inst->body);
                return false;
            }
            default:
                return false;
        }
    }

    void emitAssertionExpr(const AssertionExpr& ae) {
        if (ae.kind == AssertionExprKind::Simple) {
            auto& s = ae.as<SimpleAssertionExpr>();
            if (auto* inst = s.expr.as_if<AssertionInstanceExpression>()) {
                if (s.repetition.has_value()) {
                    jw.startObject();
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("seq_with_match"));
                    jw.writeProperty("expr"); emitAssertionExpr(inst->body);
                    jw.writeProperty("repetition"); emitRepetition(*s.repetition);
                    jw.endObject();
                } else {
                    emitAssertionExpr(inst->body);
                }
                return;
            }
        }
        jw.startObject();
        switch (ae.kind) {
            case AssertionExprKind::Simple: {
                auto& s = ae.as<SimpleAssertionExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("simple"));
                jw.writeProperty("expr"); emitExpr(s.expr);
                if (s.repetition.has_value()) {
                    jw.writeProperty("repetition"); emitRepetition(*s.repetition);
                }
                break;
            }
            case AssertionExprKind::SequenceWithMatch: {
                auto& sm = ae.as<SequenceWithMatchExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("seq_with_match"));
                jw.writeProperty("expr"); emitAssertionExpr(sm.expr);
                if (sm.repetition.has_value()) {
                    jw.writeProperty("repetition"); emitRepetition(*sm.repetition);
                }
                break;
            }
            case AssertionExprKind::FirstMatch: {
                auto& fm = ae.as<FirstMatchAssertionExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("first_match"));
                jw.writeProperty("expr"); emitAssertionExpr(fm.seq);
                break;
            }
            case AssertionExprKind::Conditional: {
                auto& ca = ae.as<ConditionalAssertionExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("conditional"));
                jw.writeProperty("cond"); emitExpr(ca.condition);
                jw.writeProperty("if_expr"); emitAssertionExpr(ca.ifExpr);
                if (ca.elseExpr) {
                    jw.writeProperty("else_expr"); emitAssertionExpr(*ca.elseExpr);
                }
                break;
            }
            case AssertionExprKind::Clocking: {
                auto& c = ae.as<ClockingAssertionExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("clocking"));
                jw.writeProperty("clocking"); emitTiming(c.clocking);
                jw.writeProperty("expr"); emitAssertionExpr(c.expr);
                break;
            }
            case AssertionExprKind::DisableIff: {
                auto& d = ae.as<DisableIffAssertionExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("disable_iff"));
                jw.writeProperty("cond"); emitExpr(d.condition);
                jw.writeProperty("expr"); emitAssertionExpr(d.expr);
                break;
            }
            case AssertionExprKind::Unary: {
                auto& u = ae.as<UnaryAssertionExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("unary"));
                jw.writeProperty("op"); jw.writeValue(toString(u.op));
                jw.writeProperty("expr"); emitAssertionExpr(u.expr);
                break;
            }
            case AssertionExprKind::Binary: {
                auto& b = ae.as<BinaryAssertionExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                jw.writeProperty("op"); jw.writeValue(toString(b.op));
                jw.writeProperty("left"); emitAssertionExpr(b.left);
                jw.writeProperty("right"); emitAssertionExpr(b.right);
                break;
            }
            case AssertionExprKind::SequenceConcat: {
                auto& sc = ae.as<SequenceConcatExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("seq_concat"));
                jw.writeProperty("elements");
                jw.startArray();
                for (auto& el : sc.elements) {
                    jw.startObject();
                    jw.writeProperty("delay_min"); jw.writeValue(static_cast<uint64_t>(el.delay.min));
                    if (el.delay.max.has_value()) {
                        jw.writeProperty("delay_max"); jw.writeValue(static_cast<uint64_t>(*el.delay.max));
                    }
                    jw.writeProperty("expr"); emitAssertionExpr(*el.sequence);
                    jw.endObject();
                }
                jw.endArray();
                break;
            }
            case AssertionExprKind::StrongWeak: {
                auto& sw = ae.as<StrongWeakAssertionExpr>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("strong_weak"));
                jw.writeProperty("expr"); emitAssertionExpr(sw.expr);
                break;
            }
            default:
                jw.writeProperty("kind"); jw.writeValue(std::string_view("unsupported"));
                break;
        }
        jw.endObject();
    }

    void emitStmt(const Statement& stmt) {
        jw.startObject();
        switch (stmt.kind) {
            case StatementKind::Empty:
                jw.writeProperty("kind"); jw.writeValue(std::string_view("empty"));
                break;
            case StatementKind::List: {
                auto& list = stmt.as<StatementList>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("block"));
                jw.writeProperty("items");
                jw.startArray();
                for (auto* s : list.list)
                    emitStmt(*s);
                jw.endArray();
                break;
            }
            case StatementKind::Block: {
                auto& blk = stmt.as<BlockStatement>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("block"));
                if (blk.blockSymbol && !blk.blockSymbol->name.empty()) {
                    jw.writeProperty("label"); jw.writeValue(blk.blockSymbol->name);
                }
                jw.writeProperty("items");
                jw.startArray();
                emitStmt(blk.body);
                jw.endArray();
                break;
            }
            case StatementKind::Timed: {
                auto& t = stmt.as<TimedStatement>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("timed"));
                jw.writeProperty("timing"); emitTiming(t.timing);
                jw.writeProperty("body"); emitStmt(t.stmt);
                break;
            }
            case StatementKind::ExpressionStatement: {
                auto& es = stmt.as<ExpressionStatement>();
                if (auto* ae = es.expr.as_if<AssignmentExpression>()) {
                    jw.writeProperty("kind"); jw.writeValue(std::string_view(ae->isNonBlocking() ? "nba" : "assign"));
                    jw.writeProperty("loc"); jw.writeValue(formatLoc(es.sourceRange));
                    jw.writeProperty("lhs"); emitExpr(ae->left());
                    auto* prevLhs = curAssignLhs;
                    curAssignLhs = &ae->left();
                    jw.writeProperty("rhs"); emitExpr(ae->right());
                    curAssignLhs = prevLhs;
                }
                else if (auto* ue = es.expr.as_if<UnaryExpression>();
                         ue && (ue->op == UnaryOperator::Postincrement ||
                                ue->op == UnaryOperator::Preincrement ||
                                ue->op == UnaryOperator::Postdecrement ||
                                ue->op == UnaryOperator::Predecrement)) {
                    bool isInc = (ue->op == UnaryOperator::Postincrement || ue->op == UnaryOperator::Preincrement);
                    auto& ty = ue->operand().type->getCanonicalType();
                    uint32_t w = ty.isIntegral() ? static_cast<uint32_t>(ty.getBitWidth()) : 32;
                    bool isSigned = ty.isIntegral() && ty.isSigned();
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("assign"));
                    jw.writeProperty("lhs"); emitExpr(ue->operand());
                    jw.writeProperty("rhs");
                    jw.startObject();
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                    jw.writeProperty("op"); jw.writeValue(std::string_view(isInc ? "Add" : "Subtract"));
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(w));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                    jw.writeProperty("left"); emitExpr(ue->operand());
                    jw.writeProperty("right");
                    std::string oneBits(w > 0 ? w - 1 : 0, '0');
                    if (w > 0) oneBits.push_back('1');
                    emitConst(w, oneBits, isSigned);
                    jw.endObject();
                }
                else {
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("expr_stmt"));
                    jw.writeProperty("expr"); emitExpr(es.expr);
                }
                break;
            }
            case StatementKind::Conditional: {
                auto& cs = stmt.as<ConditionalStatement>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("if"));
                jw.writeProperty("check"); jw.writeValue(toString(cs.check));
                jw.writeProperty("loc"); jw.writeValue(formatLoc(cs.sourceRange));
                jw.writeProperty("cond");
                if (!cs.conditions.empty()) {
                    emitExpr(*cs.conditions[0].expr);
                } else {
                    emitConst(1, "1", false);
                }
                jw.writeProperty("then"); emitStmt(cs.ifTrue);
                if (cs.ifFalse) {
                    jw.writeProperty("else"); emitStmt(*cs.ifFalse);
                }
                break;
            }
            case StatementKind::Case: {
                auto& cs = stmt.as<CaseStatement>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("case"));
                jw.writeProperty("check"); jw.writeValue(toString(cs.check));
                jw.writeProperty("loc"); jw.writeValue(formatLoc(cs.sourceRange));
                std::string ck = "normal";
                if (cs.condition == CaseStatementCondition::WildcardJustZ) ck = "casez";
                else if (cs.condition == CaseStatementCondition::WildcardXOrZ) ck = "casex";
                else if (cs.condition == CaseStatementCondition::Inside) ck = "inside";
                jw.writeProperty("case_kind"); jw.writeValue(ck);
                jw.writeProperty("expr"); emitExpr(cs.expr);
                jw.writeProperty("items");
                jw.startArray();
                for (auto& item : cs.items) {
                    jw.startObject();
                    jw.writeProperty("exprs");
                    jw.startArray();
                    for (auto* e : item.expressions)
                        emitExpr(*e);
                    jw.endArray();
                    jw.writeProperty("body"); emitStmt(*item.stmt);
                    jw.endObject();
                }
                jw.endArray();
                if (cs.defaultCase) {
                    jw.writeProperty("default"); emitStmt(*cs.defaultCase);
                }
                break;
            }
            case StatementKind::ImmediateAssertion: {
                auto& ia = stmt.as<ImmediateAssertionStatement>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("immediate_assert"));
                jw.writeProperty("assert_kind"); jw.writeValue(assertKindStr(ia.assertionKind));
                jw.writeProperty("cond"); emitExpr(ia.cond);
                jw.writeProperty("loc"); jw.writeValue(formatLoc(ia.sourceRange));
                break;
            }
            case StatementKind::ConcurrentAssertion: {
                auto& ca = stmt.as<ConcurrentAssertionStatement>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("concurrent_assert"));
                jw.writeProperty("assert_kind"); jw.writeValue(assertKindStr(ca.assertionKind));
                jw.writeProperty("prop");
                const ClockingBlockSymbol* defCb = nullptr;
                if (!hasExplicitClocking(ca.propertySpec) && curScope) {
                    if (const Symbol* dc = comp.getDefaultClocking(*curScope))
                        defCb = dc->as_if<ClockingBlockSymbol>();
                }
                const Expression* defDis = nullptr;
                if (!hasExplicitDisable(ca.propertySpec) && curScope) {
                    defDis = comp.getDefaultDisable(*curScope);
                }
                if (defCb) {
                    jw.startObject();
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("clocking"));
                    jw.writeProperty("clocking"); emitTiming(defCb->getEvent());
                    jw.writeProperty("expr");
                }
                if (defDis) {
                    jw.startObject();
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("disable_iff"));
                    jw.writeProperty("cond"); emitExpr(*defDis);
                    jw.writeProperty("expr");
                }
                emitAssertionExpr(ca.propertySpec);
                if (defDis) {
                    jw.endObject();
                }
                if (defCb) {
                    jw.endObject();
                }
                jw.writeProperty("loc"); jw.writeValue(formatLoc(ca.sourceRange));
                break;
            }
            case StatementKind::ForLoop: {
                auto& fl = stmt.as<ForLoopStatement>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("for_loop"));
                jw.writeProperty("loc"); jw.writeValue(formatLoc(fl.sourceRange));
                if (!fl.loopVars.empty()) {
                    auto* lv = fl.loopVars[0];
                    auto it = symNames.find(lv);
                    std::string lvName = (it != symNames.end()) ? it->second : std::string(lv->name);
                    jw.writeProperty("loop_var"); jw.writeValue(lvName);
                    if (auto* init = lv->getInitializer()) {
                        jw.writeProperty("init"); emitExpr(*init);
                    }
                } else if (!fl.initializers.empty()) {
                    if (auto* ae = fl.initializers[0]->as_if<AssignmentExpression>()) {
                        if (auto* nv = ae->left().as_if<ValueExpressionBase>()) {
                            auto it = symNames.find(&nv->symbol);
                            std::string lvName = (it != symNames.end()) ? it->second : std::string(nv->symbol.name);
                            jw.writeProperty("loop_var"); jw.writeValue(lvName);
                        }
                        jw.writeProperty("init"); emitExpr(ae->right());
                    }
                }
                if (fl.stopExpr) {
                    jw.writeProperty("stop"); emitExpr(*fl.stopExpr);
                }
                if (!fl.steps.empty()) {
                    jw.writeProperty("step"); emitExpr(*fl.steps[0]);
                }
                jw.writeProperty("body"); emitStmt(fl.body);
                break;
            }
            case StatementKind::RepeatLoop: {
                auto& rl = stmt.as<RepeatLoopStatement>();
                EvalContext evalCtx(ASTContext(comp.getRoot(), LookupLocation::max));
                auto cv = rl.count.eval(evalCtx);
                uint64_t cnt = cv.isInteger() ? cv.integer().as<uint64_t>().value_or(0) : 0;
                jw.writeProperty("kind"); jw.writeValue(std::string_view("repeat_loop"));
                jw.writeProperty("count"); jw.writeValue(cnt);
                jw.writeProperty("body"); emitStmt(rl.body);
                break;
            }
            case StatementKind::Return: {
                auto& rs = stmt.as<ReturnStatement>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("return"));
                if (rs.expr) {
                    jw.writeProperty("expr"); emitExpr(*rs.expr);
                }
                break;
            }
            case StatementKind::VariableDeclaration: {
                const auto& vd = stmt.as<VariableDeclStatement>();
                const auto& var = vd.symbol;
                const auto& t = var.getType();
                uint32_t width = t.isIntegral() ? static_cast<uint32_t>(t.getBitWidth()) : 1;
                if (width == 0) width = 1;
                bool isSigned = t.isSigned();
                auto it = symNames.find(&var);
                std::string name = (it != symNames.end()) ? it->second : std::string(var.name);
                jw.writeProperty("kind"); jw.writeValue(std::string_view("var_decl"));
                jw.writeProperty("name"); jw.writeValue(name);
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                if (const auto* init = var.getInitializer()) {
                    jw.writeProperty("init"); emitExpr(*init);
                }
                break;
            }
            default:
                jw.writeProperty("kind"); jw.writeValue(std::string_view("unsupported"));
                jw.writeProperty("loc"); jw.writeValue(formatLoc(stmt.sourceRange));
                break;
        }
        jw.endObject();
    }

    std::string assertKindStr(AssertionKind k) const {
        switch (k) {
            case AssertionKind::Assert: return "assert";
            case AssertionKind::Assume: return "assume";
            case AssertionKind::CoverProperty:
            case AssertionKind::CoverSequence: return "cover";
            case AssertionKind::Restrict: return "assume";
            default: return "assert";
        }
    }

    void emitConst(uint32_t width, const std::string& bits, bool isSigned) {
        jw.startObject();
        jw.writeProperty("kind"); jw.writeValue(std::string_view("const"));
        jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
        jw.writeProperty("signed"); jw.writeValue(isSigned);
        jw.writeProperty("bits"); jw.writeValue(bits);
        jw.endObject();
    }

    void emitExpr(const Expression& expr) {
        auto& ty = expr.type->getCanonicalType();
        uint32_t width = ty.isIntegral() ? static_cast<uint32_t>(ty.getBitWidth()) : 1;
        bool isSigned = ty.isIntegral() && ty.isSigned();

        // Fast-path compile-time constants (literals, parameters, localparams, enum values).
        if (expr.kind == ExpressionKind::IntegerLiteral) {
            auto& lit = expr.as<IntegerLiteral>();
            auto val = lit.getValue();
            jw.startObject();
            jw.writeProperty("kind"); jw.writeValue(std::string_view("const"));
            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
            jw.writeProperty("signed"); jw.writeValue(isSigned);
            jw.writeProperty("bits"); jw.writeValue(svIntToBinary(val, width));
            if (val.hasUnknown()) {
                jw.writeProperty("mask_z"); jw.writeValue(svIntToMask(val, width, false));
                jw.writeProperty("mask_xz"); jw.writeValue(svIntToMask(val, width, true));
            }
            jw.endObject();
            return;
        }
        if (expr.kind == ExpressionKind::UnbasedUnsizedIntegerLiteral) {
            auto& lit = expr.as<UnbasedUnsizedIntegerLiteral>();
            auto val = lit.getValue();
            emitConst(width, svIntToBinary(val, width), isSigned);
            return;
        }
        if (expr.kind == ExpressionKind::NamedValue || expr.kind == ExpressionKind::HierarchicalValue) {
            auto& nv = expr.as<ValueExpressionBase>();
            if (nv.symbol.kind == SymbolKind::Parameter || nv.symbol.kind == SymbolKind::EnumValue ||
                nv.symbol.kind == SymbolKind::Genvar) {
                EvalContext evalCtx(ASTContext(comp.getRoot(), LookupLocation::max));
                auto cv = expr.eval(evalCtx);
                if (cv.isInteger()) {
                    emitConst(width, svIntToBinary(cv.integer(), width), isSigned);
                    return;
                }
                if (cv.isUnpacked()) {
                    auto emitConstVal = [&](auto&& self, const ConstantValue& v, const Type& t) -> void {
                        const Type& ct = t.getCanonicalType();
                        if (v.isInteger()) {
                            uint32_t w = ct.isIntegral() ? static_cast<uint32_t>(ct.getBitWidth()) : 32;
                            if (w == 0) w = 1;
                            emitConst(w, svIntToBinary(v.integer(), w), ct.isSigned());
                        } else if (v.isUnpacked()) {
                            auto elems = v.elements();
                            const Type* elemTy = ct.getArrayElementType();
                            int64_t rl = 0;
                            int64_t rr = static_cast<int64_t>(elems.size()) - 1;
                            if (ct.isFixedSize()) {
                                auto r = ct.getFixedRange();
                                rl = r.left;
                                rr = r.right;
                            }
                            jw.startObject();
                            jw.writeProperty("kind"); jw.writeValue(std::string_view("const_array"));
                            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(1));
                            jw.writeProperty("signed"); jw.writeValue(false);
                            jw.writeProperty("range_left"); jw.writeValue(rl);
                            jw.writeProperty("range_right"); jw.writeValue(rr);
                            jw.writeProperty("elems");
                            jw.startArray();
                            for (const auto& e : elems) {
                                self(self, e, elemTy ? *elemTy : ct);
                            }
                            jw.endArray();
                            jw.endObject();
                        } else {
                            emitConst(1, "0", false);
                        }
                    };
                    emitConstVal(emitConstVal, cv, *expr.type);
                    return;
                }
            }
            const Symbol* targetSym = &nv.symbol;
            if (auto* mp = targetSym->as_if<ModportPortSymbol>()) {
                if (mp->internalSymbol) {
                    targetSym = mp->internalSymbol;
                } else if (auto* ce = mp->getConnectionExpr()) {
                    emitExpr(*ce);
                    return;
                }
            }
            auto it = symNames.find(targetSym);
            std::string name = (it != symNames.end()) ? it->second : std::string(targetSym->name);
            jw.startObject();
            jw.writeProperty("kind"); jw.writeValue(std::string_view("ref"));
            jw.writeProperty("name"); jw.writeValue(name);
            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
            jw.writeProperty("signed"); jw.writeValue(isSigned);
            jw.endObject();
            return;
        }

        if (expr.kind == ExpressionKind::LValueReference && curAssignLhs) {
            emitExpr(*curAssignLhs);
            return;
        }

        jw.startObject();
        switch (expr.kind) {
            case ExpressionKind::Conversion: {
                auto& conv = expr.as<ConversionExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("conv"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("operand"); emitExpr(conv.operand());
                break;
            }
            case ExpressionKind::UnaryOp: {
                auto& u = expr.as<UnaryExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("unary"));
                jw.writeProperty("op"); jw.writeValue(toString(u.op));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("operand"); emitExpr(u.operand());
                break;
            }
            case ExpressionKind::BinaryOp: {
                auto& b = expr.as<BinaryExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                jw.writeProperty("op"); jw.writeValue(toString(b.op));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("left"); emitExpr(b.left());
                jw.writeProperty("right"); emitExpr(b.right());
                break;
            }
            case ExpressionKind::Inside: {
                auto& ins = expr.as<InsideExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("inside"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(1));
                jw.writeProperty("signed"); jw.writeValue(false);
                jw.writeProperty("left"); emitExpr(ins.left());
                jw.writeProperty("ranges");
                jw.startArray();
                for (auto* r : ins.rangeList())
                    emitExpr(*r);
                jw.endArray();
                break;
            }
            case ExpressionKind::ValueRange: {
                auto& vr = expr.as<ValueRangeExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("value_range"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("left"); emitExpr(vr.left());
                jw.writeProperty("right"); emitExpr(vr.right());
                break;
            }
            case ExpressionKind::Streaming: {
                auto& sc = expr.as<StreamingConcatenationExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("streaming"));
                uint64_t bw = sc.getBitstreamWidth();
                jw.writeProperty("width"); jw.writeValue(bw > 0 ? bw : static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(false);
                jw.writeProperty("slice_size"); jw.writeValue(static_cast<uint64_t>(sc.getSliceSize()));
                jw.writeProperty("operands");
                jw.startArray();
                for (auto& st : sc.streams())
                    emitExpr(*st.operand);
                jw.endArray();
                break;
            }
            case ExpressionKind::SimpleAssignmentPattern:
            case ExpressionKind::StructuredAssignmentPattern:
            case ExpressionKind::ReplicatedAssignmentPattern: {
                auto& pat = static_cast<const AssignmentPatternExpressionBase&>(expr);
                jw.writeProperty("kind"); jw.writeValue(std::string_view("concat"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("operands");
                jw.startArray();
                for (auto* el : pat.elements())
                    emitExpr(*el);
                jw.endArray();
                break;
            }
            case ExpressionKind::Assignment: {
                auto& ae = expr.as<AssignmentExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("assign_expr"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("lhs"); emitExpr(ae.left());
                auto* prevLhs = curAssignLhs;
                curAssignLhs = &ae.left();
                jw.writeProperty("rhs"); emitExpr(ae.right());
                curAssignLhs = prevLhs;
                break;
            }
            case ExpressionKind::ConditionalOp: {
                auto& c = expr.as<ConditionalExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("ternary"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("cond"); emitExpr(*c.conditions[0].expr);
                jw.writeProperty("then"); emitExpr(c.left());
                jw.writeProperty("else"); emitExpr(c.right());
                break;
            }
            case ExpressionKind::Concatenation: {
                auto& cat = expr.as<ConcatenationExpression>();
                jw.writeProperty("kind"); jw.writeValue(std::string_view("concat"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("operands");
                jw.startArray();
                for (auto* op : cat.operands())
                    emitExpr(*op);
                jw.endArray();
                break;
            }
            case ExpressionKind::Replication: {
                auto& rep = expr.as<ReplicationExpression>();
                EvalContext evalCtx(ASTContext(comp.getRoot(), LookupLocation::max));
                auto cv = rep.count().eval(evalCtx);
                uint64_t count = cv.isInteger() ? cv.integer().as<uint64_t>().value_or(1) : 1;
                jw.writeProperty("kind"); jw.writeValue(std::string_view("replicate"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("count"); jw.writeValue(count);
                jw.writeProperty("concat"); emitExpr(rep.concat());
                break;
            }
            case ExpressionKind::ElementSelect: {
                auto& es = expr.as<ElementSelectExpression>();
                auto& valTy = es.value().type->getCanonicalType();
                if (valTy.isUnpackedArray()) {
                    EvalContext evalCtx(ASTContext(comp.getRoot(), LookupLocation::max));
                    auto cv = expr.eval(evalCtx);
                    if (cv.isInteger()) {
                        jw.writeProperty("kind"); jw.writeValue(std::string_view("const"));
                        jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                        jw.writeProperty("signed"); jw.writeValue(isSigned);
                        jw.writeProperty("bits"); jw.writeValue(svIntToBinary(cv.integer(), width));
                        break;
                    }
                    // Unwind nested unpacked-array ElementSelect chains (e.g. arr[i][j]) into a
                    // single linearized 1D mem_select matching the flattened memory layout.
                    struct DimStep {
                        const Expression* selector;
                        int32_t lower;
                        uint32_t dimWidth;
                    };
                    std::vector<DimStep> revChain;
                    const Expression* curVal = &es.value();
                    revChain.push_back(DimStep{&es.selector(), valTy.getFixedRange().lower(),
                                               static_cast<uint32_t>(valTy.getFixedRange().width())});
                    while (curVal->kind == ExpressionKind::ElementSelect) {
                        auto& inner = curVal->as<ElementSelectExpression>();
                        auto& innerValTy = inner.value().type->getCanonicalType();
                        if (!innerValTy.isUnpackedArray()) break;
                        revChain.push_back(DimStep{&inner.selector(), innerValTy.getFixedRange().lower(),
                                                   static_cast<uint32_t>(innerValTy.getFixedRange().width())});
                        curVal = &inner.value();
                    }
                    bool isConstParamArray =
                        (curVal->kind == ExpressionKind::NamedValue ||
                         curVal->kind == ExpressionKind::HierarchicalValue) &&
                        curVal->as<ValueExpressionBase>().symbol.kind == SymbolKind::Parameter;
                    jw.writeProperty("kind");
                    jw.writeValue(std::string_view("mem_select"));
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                    if (isConstParamArray || revChain.size() == 1) {
                        jw.writeProperty("value"); emitExpr(es.value());
                        jw.writeProperty("selector"); emitExpr(es.selector());
                    } else {
                        jw.writeProperty("value"); emitExpr(*curVal);
                        jw.writeProperty("selector");
                        // Compute row-major strides from inner to outer dimensions.
                        std::vector<uint32_t> strides(revChain.size(), 1);
                        for (size_t i = 1; i < revChain.size(); i++) {
                            strides[i] = strides[i - 1] * revChain[i - 1].dimWidth;
                        }
                        auto emitConst32 = [&](uint32_t v) {
                            jw.startObject();
                            jw.writeProperty("kind"); jw.writeValue(std::string_view("const"));
                            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(32));
                            jw.writeProperty("signed"); jw.writeValue(false);
                            jw.writeProperty("bits"); jw.writeValue(svIntToBinary(SVInt(32, v, false), 32));
                            jw.endObject();
                        };
                        auto emitTerm = [&](size_t idx) {
                            auto& step = revChain[idx];
                            auto emitShifted = [&]() {
                                if (step.lower == 0) {
                                    emitExpr(*step.selector);
                                } else {
                                    jw.startObject();
                                    jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(32));
                                    jw.writeProperty("signed"); jw.writeValue(false);
                                    jw.writeProperty("op"); jw.writeValue(std::string_view("Subtract"));
                                    jw.writeProperty("left"); emitExpr(*step.selector);
                                    jw.writeProperty("right"); emitConst32(static_cast<uint32_t>(step.lower));
                                    jw.endObject();
                                }
                            };
                            if (strides[idx] == 1) {
                                emitShifted();
                            } else {
                                jw.startObject();
                                jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(32));
                                jw.writeProperty("signed"); jw.writeValue(false);
                                jw.writeProperty("op"); jw.writeValue(std::string_view("Multiply"));
                                jw.writeProperty("left"); emitShifted();
                                jw.writeProperty("right"); emitConst32(strides[idx]);
                                jw.endObject();
                            }
                        };
                        std::function<void(size_t)> emitSum = [&](size_t idx) {
                            if (idx == 0) {
                                emitTerm(0);
                            } else {
                                jw.startObject();
                                jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(32));
                                jw.writeProperty("signed"); jw.writeValue(false);
                                jw.writeProperty("op"); jw.writeValue(std::string_view("Add"));
                                jw.writeProperty("left"); emitSum(idx - 1);
                                jw.writeProperty("right"); emitTerm(idx);
                                jw.endObject();
                            }
                        };
                        emitSum(revChain.size() - 1);
                    }
                } else {
                    jw.writeProperty("kind");
                    jw.writeValue(std::string_view("bit_select"));
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                    jw.writeProperty("value"); emitExpr(es.value());
                    jw.writeProperty("selector"); emitExpr(es.selector());
                    if (valTy.isIntegral()) {
                        auto range = valTy.getFixedRange();
                        jw.writeProperty("range_left"); jw.writeValue(static_cast<int64_t>(range.left));
                        jw.writeProperty("range_right"); jw.writeValue(static_cast<int64_t>(range.right));
                    }
                }
                break;
            }
            case ExpressionKind::RangeSelect: {
                auto& rs = expr.as<RangeSelectExpression>();
                auto& valTy = rs.value().type->getCanonicalType();
                EvalContext evalCtx(ASTContext(comp.getRoot(), LookupLocation::max));
                auto lcv = rs.left().eval(evalCtx);
                auto rcv = rs.right().eval(evalCtx);
                uint64_t valBits = valTy.isIntegral() ? static_cast<uint64_t>(valTy.getBitWidth()) : 0;
                ConstantRange range = valTy.isIntegral() ? valTy.getFixedRange() : ConstantRange{0, 0};
                uint64_t rangeLen = valTy.isIntegral() ? static_cast<uint64_t>(range.width()) : 0;
                uint64_t elemW = (rangeLen > 0 && valBits > rangeLen && (valBits % rangeLen) == 0)
                                     ? (valBits / rangeLen)
                                     : 1;
                jw.writeProperty("kind"); jw.writeValue(std::string_view("range_select"));
                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                jw.writeProperty("signed"); jw.writeValue(isSigned);
                jw.writeProperty("value"); emitExpr(rs.value());
                if (elemW > 1) {
                    auto elemPos = [&](int64_t idx) -> int64_t {
                        return range.left >= range.right ? (idx - range.right) : (range.right - idx);
                    };
                    if (rs.getSelectionKind() == RangeSelectionKind::Simple && lcv.isInteger() && rcv.isInteger()) {
                        int64_t pl = elemPos(lcv.integer().as<int64_t>().value_or(0));
                        int64_t pr = elemPos(rcv.integer().as<int64_t>().value_or(0));
                        int64_t lo_e = std::min(pl, pr);
                        int64_t hi_e = std::max(pl, pr);
                        jw.writeProperty("sel_kind"); jw.writeValue(std::string_view("simple"));
                        jw.writeProperty("left_const"); jw.writeValue((hi_e + 1) * static_cast<int64_t>(elemW) - 1);
                        jw.writeProperty("right_const"); jw.writeValue(lo_e * static_cast<int64_t>(elemW));
                    } else if ((rs.getSelectionKind() == RangeSelectionKind::IndexedUp ||
                                rs.getSelectionKind() == RangeSelectionKind::IndexedDown) &&
                               lcv.isInteger() && rcv.isInteger()) {
                        int64_t basePos = elemPos(lcv.integer().as<int64_t>().value_or(0));
                        int64_t cnt = rcv.integer().as<int64_t>().value_or(1);
                        bool goesUp = (rs.getSelectionKind() == RangeSelectionKind::IndexedUp) == (range.left >= range.right);
                        int64_t lo_e = goesUp ? basePos : (basePos - cnt + 1);
                        int64_t hi_e = goesUp ? (basePos + cnt - 1) : basePos;
                        jw.writeProperty("sel_kind"); jw.writeValue(std::string_view("simple"));
                        jw.writeProperty("left_const"); jw.writeValue((hi_e + 1) * static_cast<int64_t>(elemW) - 1);
                        jw.writeProperty("right_const"); jw.writeValue(lo_e * static_cast<int64_t>(elemW));
                    } else {
                        std::string selKind = "simple";
                        if (rs.getSelectionKind() == RangeSelectionKind::IndexedUp) selKind = "indexed_up";
                        else if (rs.getSelectionKind() == RangeSelectionKind::IndexedDown) selKind = "indexed_down";
                        jw.writeProperty("sel_kind"); jw.writeValue(selKind);
                        auto emitConst32 = [&](int64_t v) {
                            jw.startObject();
                            jw.writeProperty("kind"); jw.writeValue(std::string_view("const"));
                            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(32));
                            jw.writeProperty("signed"); jw.writeValue(true);
                            jw.writeProperty("bits"); jw.writeValue(svIntToBinary(SVInt(32, static_cast<uint64_t>(v), true), 32));
                            jw.endObject();
                        };
                        jw.writeProperty("left");
                        auto emitSubRight = [&]() {
                            if (range.right == 0) {
                                emitExpr(rs.left());
                            } else {
                                jw.startObject();
                                jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                                jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(32));
                                jw.writeProperty("signed"); jw.writeValue(true);
                                jw.writeProperty("op"); jw.writeValue(std::string_view("Subtract"));
                                jw.writeProperty("left"); emitExpr(rs.left());
                                jw.writeProperty("right"); emitConst32(range.right);
                                jw.endObject();
                            }
                        };
                        auto emitScaled = [&]() {
                            jw.startObject();
                            jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(32));
                            jw.writeProperty("signed"); jw.writeValue(true);
                            jw.writeProperty("op"); jw.writeValue(std::string_view("Multiply"));
                            jw.writeProperty("left"); emitSubRight();
                            jw.writeProperty("right"); emitConst32(static_cast<int64_t>(elemW));
                            jw.endObject();
                        };
                        if (selKind == "indexed_down") {
                            jw.startObject();
                            jw.writeProperty("kind"); jw.writeValue(std::string_view("binary"));
                            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(32));
                            jw.writeProperty("signed"); jw.writeValue(true);
                            jw.writeProperty("op"); jw.writeValue(std::string_view("Add"));
                            jw.writeProperty("left"); emitScaled();
                            jw.writeProperty("right"); emitConst32(static_cast<int64_t>(elemW - 1));
                            jw.endObject();
                        } else {
                            emitScaled();
                        }
                        jw.writeProperty("right_const"); jw.writeValue(static_cast<int64_t>(width));
                    }
                    jw.writeProperty("range_left"); jw.writeValue(static_cast<int64_t>(valBits) - 1);
                    jw.writeProperty("range_right"); jw.writeValue(static_cast<int64_t>(0));
                } else {
                    std::string selKind = "simple";
                    if (rs.getSelectionKind() == RangeSelectionKind::IndexedUp) selKind = "indexed_up";
                    else if (rs.getSelectionKind() == RangeSelectionKind::IndexedDown) selKind = "indexed_down";
                    jw.writeProperty("sel_kind"); jw.writeValue(selKind);
                    if (lcv.isInteger()) {
                        jw.writeProperty("left_const");
                        jw.writeValue(lcv.integer().as<int64_t>().value_or(0));
                    } else {
                        jw.writeProperty("left"); emitExpr(rs.left());
                    }
                    if (rcv.isInteger()) {
                        jw.writeProperty("right_const");
                        jw.writeValue(rcv.integer().as<int64_t>().value_or(0));
                    } else {
                        jw.writeProperty("right"); emitExpr(rs.right());
                    }
                    if (valTy.isIntegral()) {
                        jw.writeProperty("range_left"); jw.writeValue(static_cast<int64_t>(range.left));
                        jw.writeProperty("range_right"); jw.writeValue(static_cast<int64_t>(range.right));
                    }
                }
                break;
            }
            case ExpressionKind::MemberAccess: {
                auto& ma = expr.as<MemberAccessExpression>();
                if (auto* fs = ma.member.as_if<FieldSymbol>()) {
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("field_select"));
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                    jw.writeProperty("bit_offset"); jw.writeValue(static_cast<uint64_t>(fs->bitOffset));
                    jw.writeProperty("value"); emitExpr(ma.value());
                } else {
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("unsupported"));
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                }
                break;
            }
            case ExpressionKind::Call: {
                auto& call = expr.as<CallExpression>();
                if (!call.isSystemCall()) {
                    EvalContext evalCtx(ASTContext(comp.getRoot(), LookupLocation::max));
                    auto cv = expr.eval(evalCtx);
                    if (cv.isInteger()) {
                        jw.writeProperty("kind"); jw.writeValue(std::string_view("const"));
                        jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                        jw.writeProperty("signed"); jw.writeValue(isSigned);
                        jw.writeProperty("bits"); jw.writeValue(svIntToBinary(cv.integer(), width));
                        break;
                    }
                    auto* sub = std::get<0>(call.subroutine);
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("func_call"));
                    jw.writeProperty("name"); jw.writeValue(sub->name);
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                    jw.writeProperty("params");
                    jw.startArray();
                    for (auto* arg : sub->getArguments()) {
                        jw.writeValue(arg->name);
                    }
                    jw.endArray();
                    jw.writeProperty("args");
                    jw.startArray();
                    for (auto* a : call.arguments())
                        emitExpr(*a);
                    jw.endArray();
                    jw.writeProperty("body");
                    emitStmt(sub->getBody());
                } else {
                    std::string_view sname = call.getSubroutineName();
                    if (sname != "$initstate" && sname != "$anyseq" && sname != "$anyconst" &&
                        sname != "$allseq" && sname != "$allconst" && sname != "$past" &&
                        sname != "$rose" && sname != "$fell" && sname != "$stable" &&
                        sname != "$changed" && sname != "$isunknown") {
                        EvalContext evalCtx(ASTContext(comp.getRoot(), LookupLocation::max));
                        auto cv = expr.eval(evalCtx);
                        if (cv.isInteger()) {
                            jw.writeProperty("kind"); jw.writeValue(std::string_view("const"));
                            jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                            jw.writeProperty("signed"); jw.writeValue(isSigned);
                            jw.writeProperty("bits"); jw.writeValue(svIntToBinary(cv.integer(), width));
                            break;
                        }
                    }
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("call"));
                    jw.writeProperty("name"); jw.writeValue(sname);
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                    jw.writeProperty("args");
                    jw.startArray();
                    for (auto* a : call.arguments())
                        emitExpr(*a);
                    jw.endArray();
                }
                break;
            }
            default: {
                // Fallback: try constant evaluation if possible.
                EvalContext evalCtx(ASTContext(comp.getRoot(), LookupLocation::max));
                auto cv = expr.eval(evalCtx);
                if (cv.isInteger()) {
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("const"));
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                    jw.writeProperty("bits"); jw.writeValue(svIntToBinary(cv.integer(), width));
                } else {
                    jw.writeProperty("kind"); jw.writeValue(std::string_view("unsupported"));
                    jw.writeProperty("width"); jw.writeValue(static_cast<uint64_t>(width));
                    jw.writeProperty("signed"); jw.writeValue(isSigned);
                }
                break;
            }
        }
        jw.endObject();
    }
};

} // namespace

extern "C" int32_t vf_slang_elaborate(
    int32_t argc,
    const char* const* argv,
    char** out_json,
    char** out_diag) {
    if (out_json) *out_json = nullptr;
    if (out_diag) *out_diag = nullptr;

    try {
        slang::driver::Driver driver;
        driver.addStandardArgs();
        if (!driver.parseCommandLine(argc, argv)) {
            if (out_diag) *out_diag = dupString("Failed to parse slang arguments");
            return 1;
        }
        if (!driver.processOptions()) {
            if (out_diag) *out_diag = dupString("Failed to process slang options");
            return 1;
        }
        if (!driver.parseAllSources()) {
            if (out_diag) *out_diag = dupString(driver.textDiagClient->getString());
            return 1;
        }

        // Detect portless bind-wrapper modules (e.g. OpenTitan / JasperGold `module *_bind_fpv;
        // bind dut_mod dut_assert ...; endmodule`). When `--top <dut>` is specified, also include
        // bind-wrapper modules in `topModules` so Slang elaborates their `bind` directives onto the
        // DUT, then emit the requested DUT top instance (not the bind wrapper).
        std::string primaryTop;
        if (!driver.options.topModules.empty()) {
            primaryTop = driver.options.topModules[0];
        }
        std::unordered_set<std::string> bindWrappers;
        for (const auto& tree : driver.syntaxTrees) {
            const auto& rootNode = tree->root();
            if (rootNode.kind != SyntaxKind::CompilationUnit) continue;
            auto& cu = rootNode.as<CompilationUnitSyntax>();
            for (const auto* member : cu.members) {
                if (member->kind != SyntaxKind::ModuleDeclaration) continue;
                auto& mod = member->as<ModuleDeclarationSyntax>();
                if (mod.header->ports != nullptr) continue;
                bool hasBind = false;
                for (const auto* m : mod.members) {
                    if (m->kind == SyntaxKind::BindDirective) {
                        hasBind = true;
                        break;
                    }
                }
                if (hasBind) {
                    std::string mname(mod.header->name.valueText());
                    if (!mname.empty()) {
                        bindWrappers.insert(mname);
                        if (!driver.options.topModules.empty()) {
                            bool already = false;
                            for (const auto& t : driver.options.topModules) {
                                if (t == mname) { already = true; break; }
                            }
                            if (!already) {
                                driver.options.topModules.push_back(mname);
                            }
                        }
                    }
                }
            }
        }

        auto compilation = driver.createCompilation();

        // Register Yosys formal verification system functions on the compilation.
        compilation->addSystemSubroutine(std::make_shared<FormalValueSubroutine>("$initstate", true));
        compilation->addSystemSubroutine(std::make_shared<FormalValueSubroutine>("$anyseq", false));
        compilation->addSystemSubroutine(std::make_shared<FormalValueSubroutine>("$anyconst", false));
        compilation->addSystemSubroutine(std::make_shared<FormalValueSubroutine>("$allseq", false));
        compilation->addSystemSubroutine(std::make_shared<FormalValueSubroutine>("$allconst", false));

        // Force full elaboration and collect all diagnostics.
        auto& root = compilation->getRoot();
        auto& diags = compilation->getAllDiagnostics();

        bool hasErrors = false;
        for (auto& d : diags) {
            if (driver.diagEngine.getSeverity(d.code, d.location) >= DiagnosticSeverity::Error) {
                hasErrors = true;
            }
        }

        driver.textDiagClient->clear();
        driver.diagEngine.clearCounts();
        for (auto& d : diags) {
            driver.diagEngine.issue(d);
        }
        std::string diagText = driver.textDiagClient->getString();
        if (diagText.empty() && !diags.empty()) {
            const SourceManager* sm = compilation->getSourceManager();
            diagText = DiagnosticEngine::reportAll(sm ? *sm : driver.sourceManager, diags);
        }
        if (out_diag && !diagText.empty()) {
            *out_diag = dupString(diagText);
        }

        if (hasErrors) {
            return 2;
        }

        if (root.topInstances.empty()) {
            if (out_diag) *out_diag = dupString("No top-level module found in Verilog sources");
            return 3;
        }

        const InstanceSymbol* top = root.topInstances[0];
        if (!primaryTop.empty()) {
            for (const auto* inst : root.topInstances) {
                if (inst->getDefinition().name == primaryTop) {
                    top = inst;
                    break;
                }
            }
        } else {
            for (const auto* inst : root.topInstances) {
                if (bindWrappers.find(std::string(inst->getDefinition().name)) == bindWrappers.end()) {
                    top = inst;
                    break;
                }
            }
        }
        JsonWriter jw;
        ElaboratedEmitter emitter(*compilation, driver.sourceManager, jw);
        emitter.emitDesign(*top);

        if (out_json) {
            *out_json = dupString(jw.view());
        }
        return 0;
    }
    catch (const std::exception& e) {
        if (out_diag) *out_diag = dupString(e.what());
        return 99;
    }
}

extern "C" void vf_slang_free_string(char* ptr) {
    std::free(ptr);
}
