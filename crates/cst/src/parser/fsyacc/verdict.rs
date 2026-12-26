//! What each production's action in pars.fsy reports, read off its text
//! by `tests/all/fsyacc_engine.rs`; do not edit. Regenerate with:
//!
//! ```text
//! BORZOI_REGENERATE_FSYACC_VERDICTS=1 nix develop -c cargo test -p borzoi-cst --test all fsyacc_engine::
//! ```

/// What a production's action reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reports {
    /// Every reduction reports an error; `raises` when it also raises
    /// FsYacc's `RecoverableParseError`, which pops to an error state.
    Always { raises: bool },
    /// It reports unless child `child` (from 1), a `recover` or `ends_*`,
    /// came through `error`; `value_dependent` when it also reports on
    /// parsed values, `may_raise` when that report may raise.
    UnlessError { child: u8, value_dependent: bool, may_raise: bool },
    /// It reports on parsed values, the compiler's settings or the
    /// language version: no claim. `may_raise` when it may raise.
    DependsOnValues { may_raise: bool },
}

/// Each production whose action reports, by production, with its rule.
pub static REPORTING: &[(u16, Reports)] = &[
    (9, Reports::DependsOnValues { may_raise: false }), // interactiveTerminator: EOF
    (19, Reports::DependsOnValues { may_raise: false }), // interactiveExpr: opt_attributes opt_access declExpr
    (33, Reports::DependsOnValues { may_raise: false }), // signatureFile: fileNamespaceSpecs EOF
    (36, Reports::DependsOnValues { may_raise: false }), // moduleIntro: moduleKeyword opt_attributes opt_access opt_rec path
    (37, Reports::DependsOnValues { may_raise: false }), // moduleIntro: moduleKeyword opt_attributes opt_access opt_rec OBLOCKSEP
    (38, Reports::DependsOnValues { may_raise: false }), // moduleIntro: moduleKeyword opt_attributes opt_access opt_rec recover
    (42, Reports::DependsOnValues { may_raise: true }), // fileNamespaceSpecs: fileModuleSpec fileNamespaceSpecList
    (46, Reports::DependsOnValues { may_raise: false }), // fileModuleSpec: opt_attributes opt_access moduleIntro moduleSpfnsPossiblyEmptyBlock
    (60, Reports::DependsOnValues { may_raise: true }), // moduleSpfn: opt_attributes opt_access moduleIntro EQUALS namedModuleAbbrevBlock
    (61, Reports::DependsOnValues { may_raise: true }), // moduleSpfn: opt_attributes opt_access moduleIntro EQUALS moduleSpecBlock
    (62, Reports::DependsOnValues { may_raise: true }), // moduleSpfn: opt_attributes opt_access moduleIntro error
    (63, Reports::DependsOnValues { may_raise: false }), // moduleSpfn: opt_attributes opt_access typeKeyword tyconSpfn tyconSpfnList
    (64, Reports::DependsOnValues { may_raise: false }), // moduleSpfn: opt_attributes opt_access exconSpfn
    (66, Reports::DependsOnValues { may_raise: false }), // valSpfn: opt_attributes opt_access VAL opt_attributes opt_inline opt_mutable opt_access nameop opt_explicitValTyparDecls COLON topTypeWithTypeConstraints optLiteralValueSpfn
    (77, Reports::DependsOnValues { may_raise: true }), // tyconSpfnRhsBlock: OBLOCKBEGIN tyconSpfnRhs opt_OBLOCKSEP classSpfnMembers opt_classSpfn oblockend opt_classSpfn
    (80, Reports::DependsOnValues { may_raise: false }), // tyconSpfnRhs: tyconClassSpfn
    (81, Reports::DependsOnValues { may_raise: true }), // tyconSpfnRhs: DELEGATE OF topType
    (84, Reports::Always { raises: false }), // tyconClassSpfn: classOrInterfaceOrStruct classSpfnBlock recover
    (87, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // classSpfnBlockKindUnspecified: OBLOCKBEGIN classSpfnMembers recover
    (91, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // classSpfnBlock: OBLOCKBEGIN classSpfnMembers recover
    (96, Reports::DependsOnValues { may_raise: false }), // classMemberSpfn: opt_attributes opt_access memberSpecFlags opt_inline opt_access nameop opt_explicitValTyparDecls COLON topTypeWithTypeConstraints classMemberSpfnGetSet optLiteralValueSpfn
    (97, Reports::DependsOnValues { may_raise: false }), // classMemberSpfn: opt_attributes opt_access interfaceMember appTypeWithoutNull
    (98, Reports::DependsOnValues { may_raise: false }), // classMemberSpfn: opt_attributes opt_access INHERIT appTypeWithoutNull
    (99, Reports::DependsOnValues { may_raise: false }), // classMemberSpfn: opt_attributes opt_access INHERIT recover
    (100, Reports::DependsOnValues { may_raise: false }), // classMemberSpfn: opt_attributes opt_access VAL fieldDecl
    (101, Reports::DependsOnValues { may_raise: false }), // classMemberSpfn: opt_attributes opt_access STATIC VAL fieldDecl
    (102, Reports::DependsOnValues { may_raise: false }), // classMemberSpfn: opt_attributes opt_access STATIC typeKeyword tyconSpfn
    (107, Reports::Always { raises: false }), // classMemberSpfnGetSet: OWITH classMemberSpfnGetSetElements error
    (108, Reports::DependsOnValues { may_raise: true }), // classMemberSpfnGetSetElements: opt_access nameop
    (109, Reports::DependsOnValues { may_raise: true }), // classMemberSpfnGetSetElements: opt_access nameop COMMA opt_access nameop
    (110, Reports::DependsOnValues { may_raise: true }), // classMemberSpfnGetSetElements: opt_access nameop COMMA recover
    (111, Reports::Always { raises: false }), // classMemberSpfnGetSetElements: OBLOCKBEGIN oblockend ODECLEND
    (117, Reports::DependsOnValues { may_raise: false }), // implementationFile: fileNamespaceImpls EOF
    (121, Reports::DependsOnValues { may_raise: true }), // fileNamespaceImpls: fileModuleImpl fileNamespaceImplList
    (125, Reports::DependsOnValues { may_raise: false }), // fileModuleImpl: opt_attributes opt_access moduleIntro moduleDefnsOrExprPossiblyEmptyOrBlock
    (133, Reports::DependsOnValues { may_raise: false }), // moduleDefnsOrExpr: opt_attributes opt_access declExpr topSeparators moduleDefnsOrExpr
    (134, Reports::DependsOnValues { may_raise: false }), // moduleDefnsOrExpr: opt_attributes opt_access declExpr topSeparators
    (135, Reports::DependsOnValues { may_raise: false }), // moduleDefnsOrExpr: opt_attributes opt_access declExpr
    (146, Reports::DependsOnValues { may_raise: false }), // moduleDefn: opt_attributes opt_access defnBindings
    (147, Reports::DependsOnValues { may_raise: false }), // moduleDefn: opt_attributes opt_access hardwhiteLetBindings
    (148, Reports::DependsOnValues { may_raise: false }), // moduleDefn: opt_attributes opt_access doBinding
    (149, Reports::DependsOnValues { may_raise: false }), // moduleDefn: opt_attributes opt_access typeKeyword tyconDefn tyconDefnList
    (150, Reports::DependsOnValues { may_raise: false }), // moduleDefn: opt_attributes opt_access exconDefn
    (151, Reports::DependsOnValues { may_raise: true }), // moduleDefn: opt_attributes opt_access moduleIntro EQUALS namedModuleDefnBlock
    (153, Reports::Always { raises: false }), // moduleDefn: attributes recover
    (169, Reports::Always { raises: false }), // wrappedNamedModuleDefn: BEGIN moduleDefnsOrExprPossiblyEmpty recover
    (178, Reports::UnlessError { child: 4, value_dependent: false, may_raise: false }), // attributeList: LBRACK_LESS attributeListElements opt_seps ends_coming_soon_or_recover
    (179, Reports::UnlessError { child: 2, value_dependent: false, may_raise: false }), // attributeList: LBRACK_LESS ends_coming_soon_or_recover
    (188, Reports::DependsOnValues { may_raise: false }), // attributeTarget: YIELD COLON
    (199, Reports::DependsOnValues { may_raise: false }), // tyconDefn: typeNameInfo opt_attributes opt_access opt_HIGH_PRECEDENCE_APP opt_simplePatterns optAsSpec EQUALS tyconDefnRhsBlock
    (200, Reports::DependsOnValues { may_raise: false }), // tyconDefn: typeNameInfo opt_attributes opt_access opt_HIGH_PRECEDENCE_APP opt_simplePatterns optAsSpec recover
    (201, Reports::DependsOnValues { may_raise: true }), // tyconDefnRhsBlock: OBLOCKBEGIN tyconDefnRhs opt_OBLOCKSEP classDefnMembers opt_classDefn oblockend opt_classDefn
    (202, Reports::UnlessError { child: 6, value_dependent: true, may_raise: true }), // tyconDefnRhsBlock: OBLOCKBEGIN tyconDefnRhs opt_OBLOCKSEP classDefnMembers opt_classDefn recover
    (206, Reports::DependsOnValues { may_raise: false }), // tyconDefnRhs: tyconClassDefn
    (207, Reports::DependsOnValues { may_raise: true }), // tyconDefnRhs: DELEGATE OF topType
    (210, Reports::Always { raises: false }), // tyconClassDefn: classOrInterfaceOrStruct classDefnBlock ends_coming_soon_or_recover
    (212, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // classDefnBlockKindUnspecified: OBLOCKBEGIN classDefnMembersAtLeastOne recover
    (214, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // classDefnBlock: OBLOCKBEGIN classDefnMembers recover
    (220, Reports::DependsOnValues { may_raise: false }), // classDefnMembersAtLeastOne: classDefnMember opt_seps classDefnMembers
    (223, Reports::Always { raises: false }), // classDefnMemberGetSet: OWITH classDefnMemberGetSetElements error
    (228, Reports::Always { raises: false }), // memberCore: opt_inline bindingPattern opt_topReturnTypeWithTypeConstraints OBLOCKSEP
    (229, Reports::Always { raises: false }), // memberCore: opt_inline bindingPattern opt_topReturnTypeWithTypeConstraints ends_coming_soon_or_recover
    (230, Reports::DependsOnValues { may_raise: true }), // memberCore: opt_inline bindingPattern opt_topReturnTypeWithTypeConstraints classDefnMemberGetSet
    (235, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access classDefnBindings
    (236, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access STATIC classDefnBindings
    (237, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access memberFlags memberCore opt_ODECLEND
    (238, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access memberFlags recover
    (239, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access interfaceMember appTypeWithoutNull opt_interfaceImplDefn
    (240, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access interfaceMember recover
    (241, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access abstractMemberFlags opt_access opt_inline nameop opt_explicitValTyparDecls COLON topTypeWithTypeConstraints classMemberSpfnGetSet opt_ODECLEND
    (242, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access abstractMemberFlags opt_access opt_inline nameop opt_explicitValTyparDecls COLON recover opt_ODECLEND
    (243, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access abstractMemberFlags opt_access opt_inline nameop opt_explicitValTyparDecls recover opt_ODECLEND
    (244, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access abstractMemberFlags opt_access opt_inline recover opt_ODECLEND
    (245, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access inheritsDefn
    (246, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access valDefnDecl opt_ODECLEND
    (247, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access STATIC valDefnDecl opt_ODECLEND
    (248, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access memberFlags autoPropsDefnDecl opt_ODECLEND
    (250, Reports::UnlessError { child: 6, value_dependent: false, may_raise: false }), // classDefnMember: opt_attributes opt_access NEW atomicPattern optAsSpec ends_coming_soon_or_recover
    (251, Reports::Always { raises: false }), // classDefnMember: opt_attributes opt_access NEW atomicPattern optAsSpec OBLOCKSEP
    (253, Reports::DependsOnValues { may_raise: false }), // classDefnMember: opt_attributes opt_access STATIC typeKeyword tyconDefn
    (258, Reports::DependsOnValues { may_raise: false }), // autoPropsDefnDecl: VAL opt_mutable opt_access ident opt_typ EQUALS typedSequentialExprBlock classMemberSpfnGetSet
    (259, Reports::DependsOnValues { may_raise: false }), // autoPropsDefnDecl: VAL opt_mutable opt_access ident opt_typ ends_coming_soon_or_recover
    (260, Reports::DependsOnValues { may_raise: false }), // autoPropsDefnDecl: VAL opt_mutable opt_access ident opt_typ OBLOCKSEP
    (261, Reports::DependsOnValues { may_raise: false }), // autoPropsDefnDecl: VAL opt_mutable opt_access recover
    (266, Reports::Always { raises: false }), // underscoreLongIdentPat: UNDERSCORE DOT
    (267, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // underscoreLongIdentPat: UNDERSCORE DOT ends_coming_soon_or_recover
    (285, Reports::UnlessError { child: 2, value_dependent: false, may_raise: false }), // inheritsDefn: INHERIT ends_coming_soon_or_recover
    (292, Reports::DependsOnValues { may_raise: false }), // baseSpec: AS ident
    (293, Reports::Always { raises: false }), // baseSpec: AS BASE
    (295, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // objectImplementationBlock: OBLOCKBEGIN objectImplementationMembers recover
    (306, Reports::Always { raises: false }), // tyconDefnOrSpfnSimpleRepr: opt_attributes opt_access path LQUOTE STRING recover
    (307, Reports::DependsOnValues { may_raise: false }), // tyconDefnOrSpfnSimpleRepr: opt_attributes opt_access typ
    (308, Reports::DependsOnValues { may_raise: false }), // tyconDefnOrSpfnSimpleRepr: opt_attributes opt_access unionTypeRepr
    (309, Reports::DependsOnValues { may_raise: false }), // tyconDefnOrSpfnSimpleRepr: opt_attributes opt_access braceFieldDeclList
    (310, Reports::DependsOnValues { may_raise: false }), // tyconDefnOrSpfnSimpleRepr: opt_attributes opt_access LPAREN HASH string HASH rparen
    (312, Reports::Always { raises: false }), // braceFieldDeclList: LBRACE recdFieldDeclList recover
    (314, Reports::Always { raises: false }), // braceFieldDeclList: LBRACE rbrace
    (318, Reports::Always { raises: false }), // braceBarFieldDeclListCore: LBRACE_BAR recdFieldDeclList recover
    (340, Reports::DependsOnValues { may_raise: false }), // typarDecl: typar AMP intersectionConstraints
    (341, Reports::DependsOnValues { may_raise: false }), // typarDecl: attributes typar AMP intersectionConstraints
    (356, Reports::Always { raises: false }), // intersectionConstraints: intersectionConstraints AMP atomType
    (358, Reports::Always { raises: false }), // intersectionConstraints: atomType
    (359, Reports::DependsOnValues { may_raise: false }), // typeConstraint: DEFAULT typar COLON typ
    (362, Reports::DependsOnValues { may_raise: false }), // typeConstraint: typar COLON IDENT STRUCT
    (364, Reports::DependsOnValues { may_raise: false }), // typeConstraint: typar COLON IDENT NULL
    (368, Reports::DependsOnValues { may_raise: true }), // typeConstraint: typar COLON IDENT typeArgsNoHpaDeprecated
    (369, Reports::DependsOnValues { may_raise: true }), // typeConstraint: typar COLON IDENT
    (379, Reports::DependsOnValues { may_raise: false }), // attrUnionCaseDecl: opt_attributes opt_access unionCaseName
    (380, Reports::DependsOnValues { may_raise: false }), // attrUnionCaseDecl: opt_attributes opt_access recover
    (381, Reports::DependsOnValues { may_raise: false }), // attrUnionCaseDecl: opt_attributes opt_access unionCaseName OF unionCaseRepr
    (382, Reports::Always { raises: false }), // attrUnionCaseDecl: opt_attributes opt_access unionCaseName unionCaseRepr
    (383, Reports::Always { raises: false }), // attrUnionCaseDecl: opt_attributes opt_access OF unionCaseRepr
    (384, Reports::Always { raises: false }), // attrUnionCaseDecl: opt_attributes opt_access OF recover
    (385, Reports::DependsOnValues { may_raise: false }), // attrUnionCaseDecl: opt_attributes opt_access unionCaseName OF recover
    (386, Reports::DependsOnValues { may_raise: false }), // attrUnionCaseDecl: opt_attributes opt_access unionCaseName COLON topType
    (387, Reports::DependsOnValues { may_raise: false }), // attrUnionCaseDecl: opt_attributes opt_access unionCaseName EQUALS atomicExpr
    (388, Reports::DependsOnValues { may_raise: false }), // attrUnionCaseDecl: opt_attributes opt_access unionCaseName EQUALS recover
    (399, Reports::Always { raises: false }), // firstUnionCaseDecl: OF unionCaseRepr
    (404, Reports::Always { raises: false }), // unionCaseReprElements: STAR unionCaseReprElements
    (409, Reports::Always { raises: false }), // unionCaseReprElement: ident COLON invalidUseOfAppTypeFunction
    (410, Reports::Always { raises: false }), // unionCaseReprElement: invalidUseOfAppTypeFunction
    (411, Reports::Always { raises: false }), // unionCaseRepr: braceFieldDeclList
    (415, Reports::DependsOnValues { may_raise: false }), // recdFieldDecl: opt_attributes fieldDecl
    (417, Reports::Always { raises: false }), // recdFieldDecl: DOT_DOT_DOT
    (430, Reports::DependsOnValues { may_raise: false }), // defnBindings: LET opt_rec localBindings
    (432, Reports::DependsOnValues { may_raise: false }), // doBinding: DO typedSequentialExprBlock
    (433, Reports::DependsOnValues { may_raise: false }), // hardwhiteLetBindings: OLET opt_rec localBindings hardwhiteDefnBindingsTerminator
    (434, Reports::DependsOnValues { may_raise: false }), // hardwhiteDoBinding: ODO typedSequentialExprBlock hardwhiteDefnBindingsTerminator
    (435, Reports::Always { raises: false }), // hardwhiteDoBinding: ODO ODECLEND
    (441, Reports::DependsOnValues { may_raise: false }), // hardwhiteDefnBindingsTerminator: recover
    (442, Reports::DependsOnValues { may_raise: false }), // cPrototype: EXTERN cRetType opt_access ident opt_HIGH_PRECEDENCE_APP LPAREN externArgs rparen
    (465, Reports::UnlessError { child: 5, value_dependent: false, may_raise: false }), // localBinding: opt_inline opt_mutable bindingPattern opt_topReturnTypeWithTypeConstraints recover
    (467, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // typedExprWithStaticOptimizationsBlock: OBLOCKBEGIN typedExprWithStaticOptimizations recover
    (477, Reports::DependsOnValues { may_raise: false }), // rawConstant: INT8
    (479, Reports::DependsOnValues { may_raise: false }), // rawConstant: INT16
    (481, Reports::DependsOnValues { may_raise: false }), // rawConstant: INT32
    (483, Reports::DependsOnValues { may_raise: false }), // rawConstant: INT64
    (485, Reports::DependsOnValues { may_raise: false }), // rawConstant: NATIVEINT
    (495, Reports::DependsOnValues { may_raise: false }), // rationalConstant: INT32 INFIX_STAR_DIV_MOD_OP INT32
    (496, Reports::DependsOnValues { may_raise: false }), // rationalConstant: MINUS INT32 INFIX_STAR_DIV_MOD_OP INT32
    (497, Reports::DependsOnValues { may_raise: false }), // rationalConstant: INT32
    (498, Reports::DependsOnValues { may_raise: false }), // rationalConstant: MINUS INT32
    (499, Reports::DependsOnValues { may_raise: false }), // atomicUnsignedRationalConstant: INT32
    (506, Reports::DependsOnValues { may_raise: false }), // ceBindingCore: opt_inline opt_mutable bindingPattern opt_topReturnTypeWithTypeConstraints
    (515, Reports::Always { raises: false }), // headBindingPattern: headBindingPattern AS
    (519, Reports::Always { raises: false }), // headBindingPattern: headBindingPattern COLON_COLON
    (525, Reports::Always { raises: false }), // tuplePatternElements: tuplePatternElements COMMA ends_coming_soon_or_recover
    (526, Reports::Always { raises: false }), // tuplePatternElements: headBindingPattern COMMA ends_coming_soon_or_recover
    (527, Reports::Always { raises: false }), // tuplePatternElements: COMMA headBindingPattern
    (528, Reports::UnlessError { child: 2, value_dependent: false, may_raise: false }), // tuplePatternElements: COMMA ends_coming_soon_or_recover
    (533, Reports::Always { raises: false }), // namePatPairs: namePatPair seps_block seps_block namePatPairs
    (545, Reports::UnlessError { child: 2, value_dependent: false, may_raise: false }), // constrPattern: COLON_QMARK recover
    (546, Reports::Always { raises: false }), // constrPattern: COLON_QMARK
    (551, Reports::Always { raises: false }), // atomicPatterns: atomicPattern HIGH_PRECEDENCE_BRACK_APP atomicPatterns
    (552, Reports::Always { raises: false }), // atomicPatterns: atomicPattern HIGH_PRECEDENCE_PAREN_APP atomicPatterns
    (567, Reports::Always { raises: false }), // atomicPattern: LPAREN parenPatternBody recover
    (569, Reports::Always { raises: false }), // atomicPattern: LPAREN recover
    (571, Reports::Always { raises: false }), // atomicPattern: STRUCT LPAREN tupleParenPatternElements recover
    (573, Reports::Always { raises: false }), // atomicPattern: STRUCT LPAREN recover
    (578, Reports::Always { raises: false }), // parenPattern: parenPattern AS
    (583, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // parenPattern: parenPattern COLON recover
    (586, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // parenPattern: parenPattern COLON_COLON recover
    (587, Reports::Always { raises: false }), // parenPattern: parenPattern COLON_COLON
    (591, Reports::Always { raises: false }), // tupleParenPatternElements: tupleParenPatternElements COMMA ends_coming_soon_or_recover
    (592, Reports::Always { raises: false }), // tupleParenPatternElements: parenPattern COMMA ends_coming_soon_or_recover
    (593, Reports::Always { raises: false }), // tupleParenPatternElements: COMMA parenPattern
    (594, Reports::UnlessError { child: 2, value_dependent: false, may_raise: false }), // tupleParenPatternElements: COMMA ends_coming_soon_or_recover
    (599, Reports::Always { raises: false }), // recordPatternElementsAux: recordPatternElement seps_block seps_block recordPatternElementsAux
    (607, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // typedSequentialExprBlock: OBLOCKBEGIN typedSequentialExpr recover
    (608, Reports::Always { raises: false }), // typedSequentialExprBlock: OBLOCKBEGIN oblockend
    (611, Reports::Always { raises: false }), // declExprBlock: OBLOCKBEGIN oblockend
    (619, Reports::DependsOnValues { may_raise: false }), // typedSequentialExprEOF: typedSequentialExpr EOF
    (625, Reports::Always { raises: false }), // sequentialExpr: hardwhiteLetBindings
    (628, Reports::DependsOnValues { may_raise: false }), // moreBinders: AND_BANG ceBindingCore EQUALS typedSequentialExprBlock IN moreBinders
    (629, Reports::DependsOnValues { may_raise: false }), // moreBinders: OAND_BANG ceBindingCore EQUALS typedSequentialExprBlock hardwhiteDefnBindingsTerminator opt_OBLOCKSEP moreBinders
    (634, Reports::Always { raises: false }), // declExpr: hardwhiteLetBindings error
    (641, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // declExpr: MATCH typedSequentialExpr recover
    (643, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // declExpr: MATCH_BANG typedSequentialExpr recover
    (645, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // declExpr: TRY typedSequentialExprBlockR recover
    (646, Reports::Always { raises: false }), // declExpr: TRY ORIGHT_BLOCK_END
    (647, Reports::Always { raises: false }), // declExpr: TRY ORIGHT_BLOCK_END withClauses
    (650, Reports::Always { raises: false }), // declExpr: IF declExpr recover
    (651, Reports::Always { raises: false }), // declExpr: IF declExpr
    (652, Reports::Always { raises: false }), // declExpr: IF recover
    (655, Reports::Always { raises: true }), // declExpr: ASSERT
    (658, Reports::Always { raises: true }), // declExpr: OASSERT
    (662, Reports::UnlessError { child: 5, value_dependent: false, may_raise: false }), // declExpr: FOR forLoopBinder doToken typedSequentialExprBlock ends_coming_soon_or_recover
    (664, Reports::UnlessError { child: 4, value_dependent: false, may_raise: false }), // declExpr: FOR forLoopBinder doToken ends_coming_soon_or_recover
    (665, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // declExpr: FOR forLoopBinder ends_coming_soon_or_recover
    (668, Reports::UnlessError { child: 5, value_dependent: false, may_raise: false }), // declExpr: FOR forLoopRange doToken typedSequentialExprBlock recover
    (670, Reports::UnlessError { child: 4, value_dependent: false, may_raise: false }), // declExpr: FOR forLoopRange doToken recover
    (671, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // declExpr: FOR forLoopRange recover
    (673, Reports::Always { raises: false }), // declExpr: FOR ends_coming_soon_or_recover
    (674, Reports::Always { raises: false }), // declExpr: FOR parenPattern error doneDeclEnd
    (675, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // declExpr: FOR parenPattern recover
    (676, Reports::DependsOnValues { may_raise: false }), // declExpr: YIELD declExpr COLON typ
    (677, Reports::DependsOnValues { may_raise: false }), // declExpr: YIELD declExpr opt_topReturnTypeWithTypeConstraints
    (680, Reports::DependsOnValues { may_raise: false }), // declExpr: YIELD_BANG declExpr COLON typ
    (681, Reports::DependsOnValues { may_raise: false }), // declExpr: YIELD_BANG declExpr opt_topReturnTypeWithTypeConstraints
    (682, Reports::DependsOnValues { may_raise: false }), // declExpr: BINDER ceBindingCore EQUALS typedSequentialExprBlock IN opt_OBLOCKSEP moreBinders typedSequentialExprBlock
    (683, Reports::DependsOnValues { may_raise: false }), // declExpr: OBINDER ceBindingCore EQUALS typedSequentialExprBlock hardwhiteDefnBindingsTerminator opt_OBLOCKSEP moreBinders typedSequentialExprBlock
    (684, Reports::Always { raises: false }), // declExpr: OBINDER ceBindingCore EQUALS typedSequentialExprBlock hardwhiteDefnBindingsTerminator opt_OBLOCKSEP error
    (685, Reports::Always { raises: false }), // declExpr: OBINDER ceBindingCore EQUALS typedSequentialExprBlock hardwhiteDefnBindingsTerminator opt_OBLOCKSEP moreBinders error
    (689, Reports::Always { raises: false }), // declExpr: RARROW typedSequentialExprBlockR
    (700, Reports::Always { raises: false }), // declExpr: declExpr JOIN_IN ends_coming_soon_or_recover
    (701, Reports::Always { raises: false }), // declExpr: declExpr JOIN_IN
    (703, Reports::Always { raises: false }), // declExpr: declExpr BAR_BAR ends_coming_soon_or_recover
    (704, Reports::Always { raises: false }), // declExpr: declExpr BAR_BAR
    (706, Reports::Always { raises: false }), // declExpr: declExpr INFIX_BAR_OP ends_coming_soon_or_recover
    (707, Reports::Always { raises: false }), // declExpr: declExpr INFIX_BAR_OP
    (709, Reports::Always { raises: false }), // declExpr: declExpr AMP_AMP ends_coming_soon_or_recover
    (710, Reports::Always { raises: false }), // declExpr: declExpr AMP_AMP
    (712, Reports::Always { raises: false }), // declExpr: declExpr INFIX_AMP_OP ends_coming_soon_or_recover
    (713, Reports::Always { raises: false }), // declExpr: declExpr INFIX_AMP_OP
    (715, Reports::Always { raises: false }), // declExpr: declExpr EQUALS ends_coming_soon_or_recover
    (716, Reports::Always { raises: false }), // declExpr: declExpr EQUALS
    (718, Reports::Always { raises: false }), // declExpr: declExpr INFIX_COMPARE_OP ends_coming_soon_or_recover
    (719, Reports::Always { raises: false }), // declExpr: declExpr INFIX_COMPARE_OP
    (721, Reports::Always { raises: false }), // declExpr: declExpr DOLLAR ends_coming_soon_or_recover
    (722, Reports::Always { raises: false }), // declExpr: declExpr DOLLAR
    (724, Reports::Always { raises: false }), // declExpr: declExpr LESS ends_coming_soon_or_recover
    (725, Reports::Always { raises: false }), // declExpr: declExpr LESS
    (727, Reports::Always { raises: false }), // declExpr: declExpr GREATER ends_coming_soon_or_recover
    (728, Reports::Always { raises: false }), // declExpr: declExpr GREATER
    (730, Reports::Always { raises: false }), // declExpr: declExpr INFIX_AT_HAT_OP ends_coming_soon_or_recover
    (732, Reports::Always { raises: false }), // declExpr: declExpr PERCENT_OP ends_coming_soon_or_recover
    (733, Reports::Always { raises: false }), // declExpr: declExpr PERCENT_OP
    (735, Reports::Always { raises: false }), // declExpr: declExpr COLON_COLON ends_coming_soon_or_recover
    (736, Reports::Always { raises: false }), // declExpr: declExpr COLON_COLON
    (738, Reports::Always { raises: false }), // declExpr: declExpr PLUS_MINUS_OP ends_coming_soon_or_recover
    (739, Reports::Always { raises: false }), // declExpr: declExpr PLUS_MINUS_OP
    (741, Reports::Always { raises: false }), // declExpr: declExpr MINUS ends_coming_soon_or_recover
    (742, Reports::Always { raises: false }), // declExpr: declExpr MINUS
    (744, Reports::Always { raises: false }), // declExpr: declExpr STAR ends_coming_soon_or_recover
    (745, Reports::Always { raises: false }), // declExpr: declExpr STAR
    (747, Reports::Always { raises: false }), // declExpr: declExpr INFIX_STAR_DIV_MOD_OP ends_coming_soon_or_recover
    (748, Reports::Always { raises: false }), // declExpr: declExpr INFIX_STAR_DIV_MOD_OP
    (750, Reports::Always { raises: false }), // declExpr: declExpr INFIX_STAR_STAR_OP ends_coming_soon_or_recover
    (751, Reports::Always { raises: false }), // declExpr: declExpr INFIX_STAR_STAR_OP
    (756, Reports::Always { raises: false }), // declExpr: DOT_DOT_DOT declExpr
    (757, Reports::Always { raises: false }), // declExpr: DOT_DOT_DOT
    (760, Reports::DependsOnValues { may_raise: false }), // whileExprCore: declExpr doToken typedSequentialExprBlock recover
    (762, Reports::DependsOnValues { may_raise: false }), // whileExprCore: declExpr recover
    (763, Reports::DependsOnValues { may_raise: false }), // whileExprCore: recover
    (769, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // withClauses: OWITH withPatternClauses recover
    (770, Reports::UnlessError { child: 2, value_dependent: false, may_raise: false }), // withClauses: OWITH recover
    (773, Reports::Always { raises: false }), // withPatternClauses: BAR barCanBeRightBeforeNull patternClauses
    (779, Reports::Always { raises: false }), // patternClauses: patternAndGuard patternResult BAR barCanBeRightBeforeNull patternClauses
    (784, Reports::Always { raises: false }), // patternClauses: parenPattern WHEN patternResult
    (785, Reports::Always { raises: false }), // patternClauses: parenPattern WHEN
    (786, Reports::Always { raises: false }), // patternClauses: parenPattern WHEN barCanBeRightBeforeNull patternClauses
    (787, Reports::Always { raises: false }), // patternClauses: parenPattern WHEN barCanBeRightBeforeNull
    (800, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // ifExprElifs: ELIF declExpr recover
    (802, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // tupleExpr: tupleExpr COMMA ends_coming_soon_or_recover
    (803, Reports::Always { raises: false }), // tupleExpr: tupleExpr COMMA COMMA declExpr
    (804, Reports::Always { raises: false }), // tupleExpr: tupleExpr COMMA COMMA ends_coming_soon_or_recover
    (805, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // tupleExpr: declExpr COMMA ends_coming_soon_or_recover
    (807, Reports::Always { raises: false }), // tupleExpr: declExpr COMMA COMMA ends_coming_soon_or_recover
    (808, Reports::Always { raises: false }), // tupleExpr: declExpr COMMA COMMA declExpr
    (809, Reports::DependsOnValues { may_raise: false }), // minusExpr: INFIX_AT_HAT_OP minusExpr
    (811, Reports::DependsOnValues { may_raise: false }), // minusExpr: PLUS_MINUS_OP minusExpr
    (812, Reports::DependsOnValues { may_raise: false }), // minusExpr: ADJACENT_PREFIX_OP minusExpr
    (813, Reports::DependsOnValues { may_raise: false }), // minusExpr: PERCENT_OP minusExpr
    (816, Reports::Always { raises: false }), // minusExpr: NEW atomType opt_HIGH_PRECEDENCE_APP atomicExprAfterType DOT atomicExprQualification
    (825, Reports::DependsOnValues { may_raise: false }), // argExpr: ADJACENT_PREFIX_OP atomicExpr
    (826, Reports::DependsOnValues { may_raise: false }), // argExpr: atomicExpr
    (828, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // atomicExpr: UNDERSCORE DOT recover
    (829, Reports::UnlessError { child: 2, value_dependent: false, may_raise: false }), // atomicExpr: UNDERSCORE recover
    (833, Reports::DependsOnValues { may_raise: false }), // atomicExpr: PREFIX_OP atomicExpr
    (843, Reports::Always { raises: false }), // atomicExpr: LBRACK listExprElements recover
    (845, Reports::Always { raises: false }), // atomicExpr: LBRACK recover
    (847, Reports::Always { raises: false }), // atomicExpr: STRUCT LPAREN tupleExpr recover
    (850, Reports::DependsOnValues { may_raise: false }), // atomicExprQualification: GLOBAL
    (851, Reports::DependsOnValues { may_raise: false }), // atomicExprQualification: 
    (852, Reports::DependsOnValues { may_raise: false }), // atomicExprQualification: recover
    (853, Reports::DependsOnValues { may_raise: false }), // atomicExprQualification: LPAREN COLON_COLON rparen DOT INT32
    (854, Reports::DependsOnValues { may_raise: false }), // atomicExprQualification: LPAREN typedSequentialExpr rparen
    (856, Reports::Always { raises: false }), // atomicExprQualification: LBRACK typedSequentialExpr recover
    (858, Reports::Always { raises: false }), // atomicExprQualification: LBRACK recover
    (871, Reports::Always { raises: false }), // beginEndExpr: BEGIN typedSequentialExpr recover
    (874, Reports::DependsOnValues { may_raise: false }), // quoteExpr: LQUOTE typedSequentialExpr RQUOTE
    (875, Reports::Always { raises: false }), // quoteExpr: LQUOTE typedSequentialExpr recover
    (877, Reports::Always { raises: false }), // quoteExpr: LQUOTE recover
    (879, Reports::Always { raises: false }), // arrayExpr: LBRACK_BAR arrayExprElements recover
    (881, Reports::Always { raises: false }), // arrayExpr: LBRACK_BAR recover
    (884, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // parenExpr: LPAREN parenExprBody ends_other_than_rparen_coming_soon_or_recover
    (886, Reports::Always { raises: false }), // parenExpr: LPAREN TYPE_COMING_SOON
    (887, Reports::Always { raises: false }), // parenExpr: LPAREN MODULE_COMING_SOON
    (888, Reports::Always { raises: false }), // parenExpr: LPAREN RBRACE_COMING_SOON
    (889, Reports::Always { raises: false }), // parenExpr: LPAREN OBLOCKEND_COMING_SOON
    (890, Reports::Always { raises: false }), // parenExpr: LPAREN recover
    (891, Reports::Always { raises: false }), // parenExpr: LPAREN COMMA declExpr rparen
    (900, Reports::Always { raises: false }), // braceExpr: LBRACE DOT_DOT_DOT rbrace
    (901, Reports::Always { raises: false }), // braceExpr: LBRACE braceExprBody recover
    (903, Reports::Always { raises: false }), // braceExpr: LBRACE recover
    (915, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // forLoopBinder: parenPattern IN ends_coming_soon_or_recover
    (916, Reports::UnlessError { child: 2, value_dependent: false, may_raise: false }), // forLoopBinder: parenPattern ends_coming_soon_or_recover
    (917, Reports::DependsOnValues { may_raise: true }), // forLoopRange: parenPattern EQUALS declExpr forLoopDirection declExpr
    (920, Reports::DependsOnValues { may_raise: false }), // inlineAssemblyExpr: HASH string opt_inlineAssemblyTypeArg optCurriedArgExprs optInlineAssemblyReturnTypes HASH
    (933, Reports::Always { raises: false }), // recdExprCore: DOT_DOT_DOT
    (934, Reports::DependsOnValues { may_raise: true }), // recdExprCore: appExpr EQUALS declExprBlock recdExprBindings opt_seps_block
    (935, Reports::DependsOnValues { may_raise: true }), // recdExprCore: appExpr EQUALS recover
    (936, Reports::Always { raises: false }), // recdExprCore: appExpr
    (937, Reports::Always { raises: false }), // recdExprCore: UNDERSCORE
    (938, Reports::Always { raises: false }), // recdExprCore: UNDERSCORE EQUALS
    (939, Reports::Always { raises: false }), // recdExprCore: UNDERSCORE EQUALS declExprBlock recdExprBindings opt_seps_block
    (940, Reports::Always { raises: false }), // recdExprCore: DOT_DOT_DOT appExpr WITH recdBinding recdExprBindings opt_seps_block
    (942, Reports::Always { raises: false }), // recdExprCore: DOT_DOT_DOT appExpr OWITH opt_seps_block OEND
    (944, Reports::Always { raises: false }), // recdExprCore: DOT_DOT_DOT appExpr OWITH recdBinding recdExprBindings opt_seps_block OEND
    (953, Reports::Always { raises: false }), // pathOrUnderscore: UNDERSCORE
    (958, Reports::Always { raises: false }), // recdBinding: pathOrUnderscore EQUALS
    (959, Reports::Always { raises: false }), // recdBinding: pathOrUnderscore EQUALS ends_coming_soon_or_recover
    (960, Reports::Always { raises: false }), // recdBinding: pathOrUnderscore
    (961, Reports::Always { raises: false }), // recdBinding: pathOrUnderscore ends_coming_soon_or_recover
    (962, Reports::Always { raises: false }), // recdBinding: DOT_DOT_DOT
    (973, Reports::DependsOnValues { may_raise: false }), // objExprBindings: WITH objectImplementationBlock opt_declEnd
    (982, Reports::Always { raises: false }), // braceBarExprCore: LBRACE_BAR recdExprCore recover
    (984, Reports::Always { raises: false }), // braceBarExprCore: LBRACE_BAR recover
    (989, Reports::UnlessError { child: 5, value_dependent: false, may_raise: false }), // anonLambdaExpr: OFUN atomicPatterns RARROW typedSequentialExprBlockR recover
    (990, Reports::Always { raises: false }), // anonLambdaExpr: OFUN atomicPatterns RARROW ORIGHT_BLOCK_END OEND
    (991, Reports::UnlessError { child: 4, value_dependent: false, may_raise: false }), // anonLambdaExpr: OFUN atomicPatterns RARROW recover
    (1002, Reports::Always { raises: false }), // opt_topReturnTypeWithTypeConstraints: COLON recover
    (1008, Reports::Always { raises: false }), // topTupleType: STAR topTupleTypeElements
    (1012, Reports::Always { raises: false }), // topTupleTypeElements: STAR topTupleTypeElements
    (1014, Reports::DependsOnValues { may_raise: true }), // topAppType: attributes appTypeCanBeNullable COLON appTypeCanBeNullable
    (1015, Reports::DependsOnValues { may_raise: true }), // topAppType: attributes appTypeCanBeNullable COLON recover
    (1019, Reports::DependsOnValues { may_raise: true }), // topAppType: appTypeCanBeNullable COLON appTypeCanBeNullable
    (1020, Reports::DependsOnValues { may_raise: true }), // topAppType: appTypeCanBeNullable COLON recover
    (1026, Reports::Always { raises: false }), // invalidUseOfAppTypeFunction: appTypeWithoutNull RARROW RARROW invalidUseOfAppTypeFunction
    (1030, Reports::Always { raises: false }), // typ: tupleType RARROW RARROW typ
    (1032, Reports::DependsOnValues { may_raise: false }), // typEOF: typ EOF
    (1035, Reports::Always { raises: false }), // tupleType: STAR tupleOrQuotTypeElements
    (1036, Reports::DependsOnValues { may_raise: false }), // tupleType: INFIX_STAR_DIV_MOD_OP tupleOrQuotTypeElements
    (1037, Reports::DependsOnValues { may_raise: false }), // tupleType: INFIX_STAR_DIV_MOD_OP recover
    (1038, Reports::DependsOnValues { may_raise: false }), // tupleType: appTypeCanBeNullable INFIX_STAR_DIV_MOD_OP tupleOrQuotTypeElements
    (1039, Reports::DependsOnValues { may_raise: false }), // tupleType: appTypeCanBeNullable INFIX_STAR_DIV_MOD_OP recover
    (1043, Reports::Always { raises: false }), // tupleOrQuotTypeElements: STAR tupleOrQuotTypeElements
    (1044, Reports::DependsOnValues { may_raise: false }), // tupleOrQuotTypeElements: appTypeCanBeNullable INFIX_STAR_DIV_MOD_OP tupleOrQuotTypeElements
    (1045, Reports::DependsOnValues { may_raise: false }), // tupleOrQuotTypeElements: appTypeCanBeNullable INFIX_STAR_DIV_MOD_OP recover
    (1046, Reports::Always { raises: false }), // tupleOrQuotTypeElements: INFIX_STAR_DIV_MOD_OP tupleOrQuotTypeElements
    (1052, Reports::DependsOnValues { may_raise: false }), // appTypeConPower: appTypeCon INFIX_AT_HAT_OP atomicRationalConstant
    (1062, Reports::DependsOnValues { may_raise: false }), // appTypeWithoutNull: intersectionType
    (1098, Reports::Always { raises: false }), // typeArgListElements: typeArgListElements COMMA dummyTypeArg
    (1101, Reports::DependsOnValues { may_raise: false }), // powerType: atomTypeOrAnonRecdType INFIX_AT_HAT_OP atomicRationalConstant
    (1103, Reports::DependsOnValues { may_raise: false }), // atomTypeOrAnonRecdType: anonRecdType
    (1108, Reports::Always { raises: false }), // atomType: LPAREN typ recover
    (1110, Reports::Always { raises: false }), // atomType: STRUCT LPAREN appTypeCanBeNullable STAR tupleOrQuotTypeElements recover
    (1111, Reports::Always { raises: false }), // atomType: STRUCT LPAREN appTypeCanBeNullable STAR recover
    (1112, Reports::Always { raises: false }), // atomType: STRUCT LPAREN appTypeCanBeNullable recover
    (1113, Reports::Always { raises: false }), // atomType: STRUCT LPAREN recover
    (1123, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // atomType: appTypeCon DOT ends_coming_soon_or_recover
    (1127, Reports::UnlessError { child: 6, value_dependent: true, may_raise: false }), // typeArgsActual: LESS typeArgActualOrDummyIfEmpty COMMA typeArgActualOrDummyIfEmpty typeArgListElements recover
    (1128, Reports::UnlessError { child: 4, value_dependent: false, may_raise: false }), // typeArgsActual: LESS typeArgActualOrDummyIfEmpty COMMA ends_coming_soon_or_recover
    (1130, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // typeArgsActual: LESS typeArgActual ends_coming_soon_or_recover
    (1132, Reports::UnlessError { child: 2, value_dependent: true, may_raise: false }), // typeArgsActual: LESS recover
    (1135, Reports::Always { raises: false }), // typeArgActual: typ EQUALS
    (1137, Reports::Always { raises: false }), // typeArgActualOrDummyIfEmpty: dummyTypeArg
    (1145, Reports::DependsOnValues { may_raise: false }), // measureTypePower: measureTypeAtom INFIX_AT_HAT_OP atomicRationalConstant
    (1146, Reports::DependsOnValues { may_raise: false }), // measureTypePower: INT32
    (1151, Reports::DependsOnValues { may_raise: false }), // measureTypeExpr: measureTypeExpr INFIX_STAR_DIV_MOD_OP measureTypeExpr
    (1152, Reports::DependsOnValues { may_raise: false }), // measureTypeExpr: INFIX_STAR_DIV_MOD_OP measureTypeExpr
    (1154, Reports::DependsOnValues { may_raise: false }), // typar: INFIX_AT_HAT_OP ident
    (1159, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // path: path DOT ends_coming_soon_or_recover
    (1161, Reports::Always { raises: false }), // opName: LPAREN error rparen
    (1165, Reports::DependsOnValues { may_raise: false }), // operatorName: PREFIX_OP
    (1184, Reports::DependsOnValues { may_raise: false }), // operatorName: FUNKY_OPERATOR_NAME
    (1188, Reports::DependsOnValues { may_raise: false }), // operatorName: LQUOTE RQUOTE
    (1189, Reports::DependsOnValues { may_raise: false }), // activePatternCaseName: IDENT
    (1196, Reports::Always { raises: false }), // pathOp: ident DOT
    (1198, Reports::UnlessError { child: 3, value_dependent: false, may_raise: false }), // pathOp: ident DOT ends_coming_soon_or_recover
    (1222, Reports::DependsOnValues { may_raise: false }), // deprecated_opt_equals: EQUALS
    (1244, Reports::Always { raises: false }), // interpolatedStringParts: INTERP_STRING_PART interpolatedStringParts
    (1247, Reports::Always { raises: false }), // interpolatedString: INTERP_STRING_BEGIN_PART interpolatedStringParts
];
