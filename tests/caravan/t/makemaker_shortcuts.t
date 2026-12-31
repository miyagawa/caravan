# caravan: for a Makefile MakeMaker wrote, caravan makes the blib directories itself (mm-dirs) and
# passes NOOP= to make (mm-noop), so make doesn't run mkdir, chmod, touch and true dozens
# of times per dist. Only when the Makefile says exactly what MakeMaker writes: one with a
# blib rule of its own, or that uses $(NOOP) inside a command, is left to make. Either way
# the build's blib tree is the same, file for file, as with both turned off.
# All of this is for the system make, which runs unless CARAVAN_ENABLE has caravan-make: see
# caravan_make.t.
use strict;
use Test::More;
use Config;
use Digest::SHA ();
use File::Find ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

local $ENV{CARAVAN_NO_AUDIT} = 1;

# touch, true, chmod and mkdir that say they ran, first in PATH: what make runs for a
# recipe is looked up there
my $shims = Path::Tiny->tempdir;
my $ran = $shims->child('ran.log');
for my $tool (qw(touch true chmod mkdir)) {
    my ($real) = grep { -x } map { "$_/$tool" } grep { $_ ne "$shims" } split /:/, $ENV{PATH};
    plan skip_all => "no $tool in PATH" unless $real;
    my $shim = $shims->child('bin', $tool);
    $shim->parent->mkpath;
    $shim->spew(qq{#!/bin/sh\necho "$tool \$*" >> "$ran"\nexec $real "\$@"\n});
    $shim->chmod(0755);
}
local $ENV{PATH} = $shims->child('bin') . ":$ENV{PATH}";

my $fixtures = Path::Tiny->tempdir;

# A dist: its files, WriteMakefile's other arguments (`args`), a postamble for its Makefile,
# and Perl for the end of its Makefile.PL (`perl`)
sub dist {
    my ($name, %arg) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $pm = "lib/$module.pm") =~ s{::}{/}g;
    my $root = $fixtures->child("build/$name-1");
    my %files = (
        $pm => qq{package $module;\nour \$VERSION = "1";\n1;\n__END__\n\n=head1 NAME\n\n$module - a test\n\n=cut\n},
        'Makefile.PL' => qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "$module", VERSION_FROM => "$pm", @{[ $arg{args} // '' ]});\n@{[ $arg{postamble} ? "sub MY::postamble { <<'MAKE' }\n$arg{postamble}MAKE\n" : '' ]}@{[ $arg{perl} // '' ]}},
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

my $plain = dist('Caravan-Test-MMPlain',
    args => q{EXE_FILES => ["script/mmplain"]},
    files => { 'script/mmplain' => "#!/usr/bin/perl\nprint 1;\n", 'lib/Caravan/Test/MMPlain/Extra.pm' => "package Caravan::Test::MMPlain::Extra;\n1;\n" },
);

my $xs = dist('Caravan-Test-MMXS',
    files => {
        'MMXS.xs' => qq{#include "EXTERN.h"\n#include "perl.h"\n#include "XSUB.h"\n\nMODULE = Caravan::Test::MMXS  PACKAGE = Caravan::Test::MMXS\n\nint\nanswer()\n  CODE:\n    RETVAL = 42;\n  OUTPUT:\n    RETVAL\n},
        'lib/Caravan/Test/MMXS.pm' => qq{package Caravan::Test::MMXS;\nour \$VERSION = "1";\nrequire XSLoader;\nXSLoader::load(__PACKAGE__, \$VERSION);\n1;\n},
    },
);

# a rule that depends on a blib directory's .exists, as MakeMaker's own rules do: the
# shortcut applies, and the rule runs as it did
my $dependent = dist('Caravan-Test-MMDependent', postamble => <<'MAKE');
pure_all :: $(INST_LIBDIR)/generated.txt

$(INST_LIBDIR)/generated.txt : stamp.txt $(INST_LIBDIR)$(DFSEP).exists $(INST_ARCHLIB)$(DFSEP).exists
	$(NOECHO) $(ECHO) generated > $(INST_LIBDIR)/generated.txt

stamp.txt : Makefile.PL
	$(NOECHO) $(TOUCH) stamp.txt
MAKE

# a rule of the dist's own for a blib directory's .exists, ahead of MakeMaker's: it runs
# when the file isn't there, so only if caravan didn't make it
my $custom = dist('Caravan-Test-MMCustom', perl => <<'PERL');
package MY;
sub top_targets {
    my $self = shift;
    $self->SUPER::top_targets(@_) . <<'MAKE';

$(INST_LIBDIR)$(DFSEP).exists :: Makefile.PL
	$(NOECHO) $(MKPATH) $(INST_LIBDIR)
	$(NOECHO) $(ECHO) custom > $(INST_LIBDIR)/custom.txt
MAKE
}
PERL

# MakeMaker's rule with a recipe line more: the Makefile.PL edits the Makefile it wrote
my $extra = dist('Caravan-Test-MMExtra', postamble => <<'MAKE', perl => <<'PERL');
pure_all :: $(INST_LIBDIR)/extra.txt

$(INST_LIBDIR)/extra.txt : pm_to_blib
	$(CP) extra.txt $(INST_LIBDIR)/extra.txt
MAKE
open my $in, '<', 'Makefile' or die $!;
my $makefile = do { local $/; <$in> };
$makefile =~ s{^(\t\$\(NOECHO\) \$\(TOUCH\) \$\(INST_LIBDIR\)\$\(DFSEP\)\.exists\n)}{$1\t\$(NOECHO) \$(ECHO) extra > extra.txt\n}m or die "no rule to edit";
open my $out, '>', 'Makefile' or die $!;
print $out $makefile;
close $out or die $!;
PERL

# $(NOOP) inside a larger command: with NOOP= it would be `&& echo`, a syntax error
my $noop = dist('Caravan-Test-MMNoop', postamble => <<'MAKE');
pure_all :: $(INST_LIBDIR)/noop.txt

$(INST_LIBDIR)/noop.txt : pm_to_blib
	$(NOECHO) $(NOOP) && $(ECHO) ran > $(INST_LIBDIR)/noop.txt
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
        my @st = lstat $_;
        $tree{$rel} = sprintf "%04o", $st[2] & 07777;
        $tree{$rel} .= sprintf " %d %s", $st[7], Digest::SHA->new(256)->addfile($_)->hexdigest if -f _;
    } }, "$blib");
    \%tree;
}

# Build $dist in a project of its own; what the shims ran, and the build's blib tree
sub build {
    my ($dist, $disable) = @_;
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires '$dist->{module}', url => 'file://$dist->{tarball}';\n");
    $ran->remove;
    # these are what the system make is given: Caravan's own make needs none of them
    local $ENV{CARAVAN_DISABLE} = $disable if defined $disable;
    $app->run('install');
    is $app->exit_code, 0, "$dist->{name} builds" . (defined $disable ? " with CARAVAN_DISABLE=$disable" : "") or diag $app->stderr;
    my $artifact = $app->repo->find($dist->{module}, "0");
    ok $artifact, "$dist->{name} has a build" or return ([], {});
    my @ran = $ran->exists ? $ran->lines({ chomp => 1 }) : ();
    return (\@ran, blib_tree($artifact->path), $app);
}

my %shortcut = (
    $plain->{name} => { dirs => 1, noop => 1 },
    $xs->{name} => { dirs => 1, noop => 1 },
    $dependent->{name} => { dirs => 1, noop => 1 },
    $custom->{name} => { dirs => 0, noop => 1 },
    $extra->{name} => { dirs => 0, noop => 1 },
    $noop->{name} => { dirs => 1, noop => 0 },
);

for my $dist ($plain, $xs, $dependent, $custom, $extra, $noop) {
    subtest $dist->{name} => sub {
        plan skip_all => "no C compiler" if $dist == $xs && !$Config{cc};
        my $want = $shortcut{ $dist->{name} };
        my ($ran, $tree) = build($dist);
        my ($ran_off, $tree_off) = build($dist, "mm-dirs,mm-noop");

        # with both off, make runs what MakeMaker's Makefile says
        my $exists = sub { scalar grep { /^touch .*\.exists$/ } @{ $_[0] } };
        my $true = sub { scalar grep { /^true\b/ } @{ $_[0] } };
        cmp_ok $exists->($ran_off), '>=', 6, "off: make touches each blib directory's .exists";
        cmp_ok $true->($ran_off), '>=', 1, "off: make runs true for \$(NOOP)";

        if ($want->{dirs}) {
            is $exists->($ran), 0, "make finds the blib directories made" or diag explain $ran;
            my %dir = map { m{^touch (.*)/\.exists$} ? ($1 => 1) : () } @$ran_off;
            my $made = sub { scalar grep { /^(?:chmod \d+|mkdir -p) (.*)$/ && $dir{$1} } @{ $_[0] } };
            cmp_ok $made->($ran_off), '>=', 12, "off: make runs mkdir and chmod for each";
            is $made->($ran), 0, "and runs no chmod or mkdir for them" or diag explain $ran;
        } else {
            is $exists->($ran), $exists->($ran_off), "a Makefile with another blib rule: make makes the directories" or diag explain $ran;
        }
        if ($want->{noop}) {
            is $true->($ran), 0, "make runs no true" or diag explain $ran;
        } else {
            is $true->($ran), $true->($ran_off), "a Makefile with \$(NOOP) inside a command keeps its true" or diag explain $ran;
        }

        is_deeply $tree, $tree_off, "the same blib tree, file for file and mode for mode";
        ok exists $tree->{"lib/" . ($dist->{module} =~ s{::}{/}gr) . ".pm"}, "with the module in it";
        my $auto = "auto/" . ($dist->{module} =~ s{::}{/}gr);
        ok exists $tree->{"$_/.exists"}, "$_/.exists" for "lib/Caravan/Test", "arch", "lib/$auto", "arch/$auto", "bin", "script";
        if ((umask) == 022) {
            is $tree->{"lib/Caravan/Test/.exists"}, "0644 0 " . Digest::SHA::sha256_hex(""), "an empty .exists";
            is $tree->{"lib/Caravan/Test"}, "0755", "PERM_DIR on the directory";
        }
        ok exists $tree->{"lib/Caravan/Test/generated.txt"}, "the rule that depends on .exists ran" if $dist == $dependent;
        ok exists $tree->{"lib/Caravan/Test/custom.txt"}, "the second .exists rule ran" if $dist == $custom;
        ok exists $tree->{"lib/Caravan/Test/extra.txt"}, "the edited .exists rule's extra line ran" if $dist == $extra;
        ok exists $tree->{"lib/Caravan/Test/noop.txt"}, "the command with \$(NOOP) in it ran" if $dist == $noop;
        ok grep({ m{^arch/auto/Caravan/Test/MMXS/MMXS\.\w+$} } keys %$tree), "the compiled extension" if $dist == $xs;
    };
}

# each flag alone
subtest "one flag at a time" => sub {
    my ($dirs_only) = build($plain, "mm-noop");
    is scalar(grep { /^touch .*\.exists$/ } @$dirs_only), 0, "mm-noop off: the directories are still made";
    cmp_ok scalar(grep { /^true\b/ } @$dirs_only), '>=', 1, "mm-noop off: make runs true";
    my ($noop_only) = build($plain, "mm-dirs");
    cmp_ok scalar(grep { /^touch .*\.exists$/ } @$noop_only), '>=', 6, "mm-dirs off: make makes the directories";
    is scalar(grep { /^true\b/ } @$noop_only), 0, "mm-dirs off: still no true";
    my ($neither) = build($plain, "mm-shell");
    cmp_ok scalar(grep { /^touch .*\.exists$/ } @$neither), '>=', 6, "mm-shell off: neither";
    cmp_ok scalar(grep { /^true\b/ } @$neither), '>=', 1;
};

# make's own environment may set anything: the Makefile is left to make
subtest "MAKEFLAGS" => sub {
    local $ENV{MAKEFLAGS} = "INST_MAN1DIR=blib/man1";
    my ($ran, $tree) = build($plain);
    cmp_ok scalar(grep { /^touch .*\.exists$/ } @$ran), '>=', 6, "make makes the directories";
    cmp_ok scalar(grep { /^true\b/ } @$ran), '>=', 1, "and runs true";
};

done_testing;
