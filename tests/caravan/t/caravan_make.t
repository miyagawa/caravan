# caravan: with CARAVAN_ENABLE=caravan-make, a Makefile MakeMaker wrote is run by Caravan's
# own make (`caravan make`), inside the caravan process, in place of the system make. The
# build's blib tree is the same, file for file, as without it (or with
# CARAVAN_DISABLE=caravan-make, which wins). make isn't started, and neither are the
# touch, chmod, mkdir and true of MakeMaker's recipes. A Makefile with something only GNU
# make does is left to the system make; with no make installed, that's an error that names
# the dist and what its Makefile needs, and every other dist still builds.
use strict;
use Test::More;
use Config;
use Digest::SHA ();
use File::Find ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

plan skip_all => "caravan make is for Unix" if $^O eq 'MSWin32';

local $ENV{CARAVAN_NO_AUDIT} = 1;
# off unless asked for: every test here asks, but the one that says so
local $ENV{CARAVAN_ENABLE} = "caravan-make";

my ($make) = grep { -x } map { "$_/make" } split /:/, $ENV{PATH};
plan skip_all => "no make in PATH to compare with" unless $make;

# make, touch, true, chmod and mkdir that say they ran, first in PATH
my $shims = Path::Tiny->tempdir;
my $ran = $shims->child('ran.log');
for my $tool (qw(make touch true chmod mkdir)) {
    my ($real) = grep { -x } map { "$_/$tool" } split /:/, $ENV{PATH};
    plan skip_all => "no $tool in PATH" unless $real;
    my $shim = $shims->child('bin', $tool);
    $shim->parent->mkpath;
    $shim->spew(qq{#!/bin/sh\necho "$tool \$*" >> "$ran"\nexec $real "\$@"\n});
    $shim->chmod(0755);
}
my $path = $ENV{PATH};
local $ENV{PATH} = $shims->child('bin') . ":$path";

# every program of PATH but make
my $nomake = Path::Tiny->tempdir;
for my $dir (reverse grep { length && -d } split /:/, $path) {
    opendir my $dh, $dir or next;
    for my $name (readdir $dh) {
        next if $name =~ /^\.\.?$/ || $name =~ /^(?:g|gnu)?make$/;
        my $link = $nomake->child($name);
        unlink $link;
        symlink "$dir/$name", $link;
    }
}

my $fixtures = Path::Tiny->tempdir;

# A dist: its files, WriteMakefile's other arguments (`args`) and a postamble for its Makefile
sub dist {
    my ($name, %arg) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $pm = "lib/$module.pm") =~ s{::}{/}g;
    my $root = $fixtures->child("build/$name-1");
    my %files = (
        $pm => qq{package $module;\nour \$VERSION = "1";\n1;\n__END__\n\n=head1 NAME\n\n$module - a test\n\n=cut\n},
        'Makefile.PL' => qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "$module", VERSION_FROM => "$pm", @{[ $arg{args} // '' ]});\n@{[ $arg{postamble} ? "sub MY::postamble { <<'MAKE' }\n$arg{postamble}MAKE\n" : '' ]}},
        't/ok.t' => qq{use Test::More tests => 1;\nuse_ok "$module";\n},
        %{ $arg{files} || {} },
    );
    for my $file (sort keys %files) {
        $root->child($file)->parent->mkpath;
        $root->child($file)->spew($files{$file});
    }
    my $tarball = $fixtures->child("$name-1.tar.gz");
    system("tar", "-C", $fixtures->child('build'), "-czf", $tarball, "$name-1") == 0 or die "tar: $?";
    return { name => $name, module => $module, tarball => $tarball };
}

my $plain = dist('Caravan-Test-CMPlain',
    args => q{EXE_FILES => ["script/cmplain"], PL_FILES => { "gen.PL" => "lib/Caravan/Test/CMPlain/Gen.pm" }, PM => { "lib/Caravan/Test/CMPlain.pm" => '$(INST_LIB)/Caravan/Test/CMPlain.pm', "lib/Caravan/Test/CMPlain/Gen.pm" => '$(INST_LIB)/Caravan/Test/CMPlain/Gen.pm', "lib/Caravan/Test/CMPlain/Auto.pm" => '$(INST_LIB)/Caravan/Test/CMPlain/Auto.pm' }},
    files => {
        'script/cmplain' => "#!/usr/bin/perl -w\nprint 1;\n",
        'gen.PL' => qq{open my \$out, '>', shift or die \$!;\nprint \$out "package Caravan::Test::CMPlain::Gen;\\n1;\\n";\n},
        # AutoSplit writes its subs under blib/lib/auto
        'lib/Caravan/Test/CMPlain/Auto.pm' => "package Caravan::Test::CMPlain::Auto;\nuse AutoLoader 'AUTOLOAD';\n1;\n__END__\n\nsub later { 1 }\n",
    },
);

my $xs = dist('Caravan-Test-CMXS',
    files => {
        'CMXS.xs' => qq{#include "EXTERN.h"\n#include "perl.h"\n#include "XSUB.h"\n\nMODULE = Caravan::Test::CMXS  PACKAGE = Caravan::Test::CMXS\n\nint\nanswer()\n  CODE:\n    RETVAL = 42;\n  OUTPUT:\n    RETVAL\n},
        'lib/Caravan/Test/CMXS.pm' => qq{package Caravan::Test::CMXS;\nour \$VERSION = "1";\nrequire XSLoader;\nXSLoader::load(__PACKAGE__, \$VERSION);\n1;\n},
    },
);

# a subdirectory with a Makefile.PL of its own: MakeMaker's `cd sub && $(MAKE)`
my $nested = dist('Caravan-Test-CMNested',
    files => {
        'Inner/Makefile.PL' => qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "Caravan::Test::CMNested::Inner", VERSION => "1");\n},
        'Inner/Inner.pm' => "package Caravan::Test::CMNested::Inner;\n1;\n",
    },
);

# rules of the dist's own, in what every make knows: a shell pipeline, variables, `$?`
my $rules = dist('Caravan-Test-CMRules', postamble => <<'MAKE');
WORDS = one two \
	three

pure_all :: $(INST_LIBDIR)/words.txt

$(INST_LIBDIR)/words.txt : Makefile.PL pm_to_blib
	$(NOECHO) for w in $(WORDS); do echo $$w; done | sort > $@
	-$(NOECHO) $(FALSE)
	$(NOECHO) $(ECHO) "$? made $(@F)" >> $@
MAKE

# a Makefile of the dist's own in a subdirectory, run with $(MAKE) and variables on its
# command line
my $submake = dist('Caravan-Test-CMSubmake', files => { 'sub/Makefile' => "\$(OUT):\n\techo \$(WORDS) > \$(OUT)\n" }, postamble => <<'MAKE');
pure_all :: $(INST_LIBDIR)/out.txt

$(INST_LIBDIR)/out.txt : sub/Makefile pm_to_blib
	cd sub && $(MAKE) WORDS="one two" OUT=out.txt
	$(CP) sub/out.txt $@
MAKE

# a pattern rule: only GNU make has those
my $gnu = dist('Caravan-Test-CMGnu', postamble => <<'MAKE', files => { 'data.in' => "data\n" });
pure_all :: $(INST_LIBDIR)/data.out

$(INST_LIBDIR)/%.out : %.in pm_to_blib
	$(CP) $< $@
MAKE

# a recipe that fails
my $broken = dist('Caravan-Test-CMBroken', postamble => <<'MAKE');
pure_all :: broken

broken :
	$(NOECHO) $(ECHO) "about to fail"
	exit 7
MAKE

# name => "mode size sha256" of every file, "mode" of every directory, in the build's blib
sub blib_tree {
    my $artifact = shift;
    my %tree;
    my $blib = $artifact->child('blib');
    File::Find::find({ no_chdir => 1, wanted => sub {
        my $rel = Path::Tiny::path($_)->relative($blib)->stringify;
        # caravan's own record of the build: when and where it ran
        return if $rel =~ m{^meta/(?:install|build)\.json$};
        # a linked extension isn't the same bytes twice everywhere
        my @st = lstat $_;
        $tree{$rel} = sprintf "%04o", $st[2] & 07777;
        $tree{$rel} .= sprintf " %d %s", $st[7], Digest::SHA->new(256)->addfile($_)->hexdigest if -f _ && $rel !~ /\.\Q$Config{dlext}\E$/;
    } }, "$blib");
    \%tree;
}

# What the shims ran, but MakeMaker's own `make -v` while Makefile.PL runs (it asks what
# kind of make it writes for)
sub ran { grep { $_ ne 'make -v' } $ran->exists ? $ran->lines({ chomp => 1 }) : () }

# Build $dist in a project of its own: what the shims ran, the build's blib tree, and the app
sub build {
    my ($dist, %opt) = @_;
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires '$dist->{module}', url => 'file://$dist->{tarball}';\n");
    $ran->remove;
    local $ENV{CARAVAN_DISABLE} = $opt{disable} if defined $opt{disable};
    local $ENV{CARAVAN_ENABLE} = $opt{enable} if defined $opt{enable};
    local $ENV{PATH} = $opt{path} if $opt{path};
    $app->run('install');
    my @ran = ran();
    return (\@ran, undef, $app) if $opt{fails};
    is $app->exit_code, 0, "$dist->{name} builds" . (defined $opt{disable} ? " with CARAVAN_DISABLE=$opt{disable}" : "") or diag $app->stderr;
    my $artifact = $app->repo->find($dist->{module}, "0");
    ok $artifact, "$dist->{name} has a build" or return ([], {}, $app);
    return (\@ran, blib_tree($artifact->path), $app);
}

subtest "off unless CARAVAN_ENABLE names it" => sub {
    my ($ran) = build($plain, enable => "");
    cmp_ok scalar(grep { /^make\b/ } @$ran), '>=', 1, "the system make runs the build" or diag explain $ran;
    my ($ran_all) = build($plain, enable => "all");
    is_deeply [grep { /^make\b/ } @$ran_all], [], "CARAVAN_ENABLE=all turns it on" or diag explain $ran_all;
};

for my $dist ($plain, $xs, $nested, $rules, $submake) {
    subtest $dist->{name} => sub {
        plan skip_all => "no C compiler" if $dist == $xs && !$Config{cc};
        my ($ran, $tree) = build($dist);
        my ($ran_off, $tree_off) = build($dist, disable => "caravan-make");

        cmp_ok scalar(grep { /^make\b/ } @$ran_off), '>=', 1, "off: the system make runs the build";
        is_deeply [grep { /^(?:make|touch|true|chmod|mkdir)\b/ } @$ran], [], "on: no make, and none of the recipes' touch, true, chmod and mkdir" or diag explain $ran;
        is_deeply $tree, $tree_off, "the same blib tree, file for file and mode for mode";
        ok exists $tree->{"lib/" . ($dist->{module} =~ s{::}{/}gr) . ".pm"}, "with the module in it";
        if ($dist == $plain) {
            ok exists $tree->{"lib/Caravan/Test/CMPlain/Gen.pm"}, "the PL_FILES module";
            ok exists $tree->{"lib/auto/Caravan/Test/CMPlain/Auto/later.al"}, "AutoSplit's file";
            like $tree->{"script/cmplain"}, qr/^0755 /, "the script, executable";
            is $tree->{"lib/Caravan/Test/CMPlain.pm"} =~ s/ .*//r, "0444", "the module, read-only" if (umask) == 022;
        }
        ok exists $tree->{"lib/Caravan/Test/CMNested/Inner.pm"}, "the subdirectory's module" if $dist == $nested;
        ok exists $tree->{"lib/Caravan/Test/words.txt"}, "the dist's own rule ran" if $dist == $rules;
        ok exists $tree->{"lib/Caravan/Test/out.txt"}, "the subdirectory's Makefile ran" if $dist == $submake;
        ok grep({ m{^arch/auto/Caravan/Test/CMXS/CMXS\.\w+$} } keys %$tree), "the compiled extension" if $dist == $xs;
    };
}

subtest "a Makefile for GNU make" => sub {
    my ($ran, $tree, $app) = build($gnu);
    cmp_ok scalar(grep { /^make\b/ } @$ran), '>=', 1, "the system make runs it" or diag explain $ran;
    ok exists $tree->{"lib/Caravan/Test/data.out"}, "and its pattern rule";
    like $app->build_log, qr/caravan make leaves this Makefile to .*: .*pattern rule/, "the log says why";

    my ($ran_nomake, undef, $failed) = build($gnu, path => "$nomake", fails => 1);
    isnt $failed->exit_code, 0, "with no make in PATH, it fails";
    like $failed->stderr, qr/Caravan-Test-CMGnu-1's Makefile needs a full make, and there's no make on PATH: .*pattern rule/, "and says what the Makefile needs" or diag $failed->stderr;
    is_deeply [grep { /^make\b/ } @$ran_nomake], [], "no make ran";
};

subtest "a Makefile from a MakeMaker that caravan make isn't checked with" => sub {
    # as a release after the newest one compared would write it
    my $newer = dist('Caravan-Test-CMNewer', files => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker;\n\$ExtUtils::MakeMaker::VERSION = "99.01";\nWriteMakefile(NAME => "Caravan::Test::CMNewer", VERSION_FROM => "lib/Caravan/Test/CMNewer.pm");\n},
    });
    my ($ran, $tree, $app) = build($newer);
    cmp_ok scalar(grep { /^make\b/ } @$ran), '>=', 1, "the system make runs it" or diag explain $ran;
    ok exists $tree->{"lib/Caravan/Test/CMNewer.pm"}, "and builds the module";
    like $app->build_log, qr/caravan make leaves this Makefile to .*: ExtUtils::MakeMaker 99\.01 wrote it/, "the log says why";
};

subtest "no make in PATH" => sub {
    for my $dist ($plain, $xs, $nested, $rules) {
        next if $dist == $xs && !$Config{cc};
        my ($ran, $tree) = build($dist, path => "$nomake");
        ok exists $tree->{"lib/" . ($dist->{module} =~ s{::}{/}gr) . ".pm"}, "$dist->{name}: the module is built";
    }
};

# `make test`, and `make install` with --use-install-command
subtest "tests and the install command" => sub {
    for my $disable (undef, "caravan-make") {
        my $app = cli(clean => 1);
        $ran->remove;
        local $ENV{CARAVAN_DISABLE} = $disable if $disable;
        my $lib = $app->dir->child('lib');
        $app->run('lib', 'install', '-t', '--use-install-command', '-L', $lib, $plain->{tarball});
        is $app->exit_code, 0, "installs with its tests" . ($disable ? " with CARAVAN_DISABLE=$disable" : "") or diag $app->stderr;
        my @make = grep { /^make\b/ } ran();
        if ($disable) {
            ok grep({ /^make test/ } @make), "off: make test" or diag explain \@make;
            ok grep({ /^make install/ } @make), "off: make install" or diag explain \@make;
        } else {
            is_deeply \@make, [], "on: no make";
        }
        like $app->build_log, qr/^t\/ok\.t \.+ ok$/m, "the test ran";
        ok -f $lib->child('lib/perl5/Caravan/Test/CMPlain.pm'), "the module is installed";
        ok -f $lib->child('lib/perl5/Caravan/Test/CMPlain/Gen.pm'), "and the generated one";
        ok -x $lib->child('bin/cmplain'), "and the script";
        ok -f $lib->child("lib/perl5/$Config{archname}/auto/Caravan/Test/CMPlain/.packlist"), "with make install's .packlist";
    }
};

subtest "a recipe that fails" => sub {
    my (undef, undef, $app) = build($broken, fails => 1);
    isnt $app->exit_code, 0, "the build fails";
    like $app->stderr, qr/about to fail/, "with the recipe's output";
    like $app->stderr, qr/caravan make: \*\*\* \[Makefile:\d+: broken\] Error 7/, "and make's line for it" or diag $app->stderr;
};

subtest "a recipe with a line that caravan make leaves to the system make" => sub {
    # with -j, a $(MAKE) line with a redirection is the system make's, which runs the
    # whole Makefile: no part of the recipe has run before that
    my $dir = Path::Tiny->tempdir;
    $dir->child('sub')->mkpath;
    $dir->child('sub/Makefile')->spew("x:\n\t\@echo sub\n");
    $dir->child('Makefile')->spew("all: gen\n\ngen:\n\techo a > \$\@\n\tcd sub && \$(MAKE) x > log\n\techo b >> \$\@\n");
    my $bin = Caravan::Test::caravan_bin();
    my $out = `cd "$dir" && CARAVAN_MAKE_TESTING=1 "$bin" make -j2 2>&1`;
    is $?, 0, "the system make finishes it" or diag $out;
    is $dir->child('gen')->slurp, "a\nb\n", "with the whole recipe run";
};

done_testing;
