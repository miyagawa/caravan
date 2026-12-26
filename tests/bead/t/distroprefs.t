# bead: CPAN.pm distroprefs. A document matching a release changes its build (pl.args and
# env, test.commandline, depends, patches, disabled); a build made with one is another
# artifact, used only where the document applies.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);

plan skip_all => "no patch" unless Bead::Test::which("patch");

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

my %dists = (
    # what its Makefile.PL saw: SEEN=* arguments and $ENV{BEAD_TEST_PREF}; its test fails
    'Bead-Test-PrefOpts-1' => {
        'Makefile.PL' => <<'PL',
use ExtUtils::MakeMaker;
my @seen = grep { /^SEEN=/ } @ARGV;
open my $fh, ">", "lib/Bead/Test/PrefOpts.pm" or die;
printf $fh qq{package Bead::Test::PrefOpts;\nour \$VERSION = "1";\nour \$ARGS = q{%s};\nour \$ENV = q{%s};\n1;\n}, "@seen", $ENV{BEAD_TEST_PREF} || '';
close $fh;
WriteMakefile(NAME => "Bead::Test::PrefOpts", VERSION => "1");
PL
        'lib/Bead/Test/PrefOpts.pm' => qq{package Bead::Test::PrefOpts;\nour \$VERSION = "1";\n1;\n},
        't/fail.t' => qq{print "1..1\\nnot ok 1 - fails unless skipped\\n";\n},
    },
    'Bead-Test-PrefDep-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::PrefDep", VERSION => "1");\n},
        'lib/Bead/Test/PrefDep.pm' => qq{package Bead::Test::PrefDep;\nour \$VERSION = "1";\n1;\n},
    },
    # doesn't configure until it's patched
    'Bead-Test-PrefPatch-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker;\ndie "unpatched\\n";\nWriteMakefile(NAME => "Bead::Test::PrefPatch", VERSION => "1");\n},
        'lib/Bead/Test/PrefPatch.pm' => qq{package Bead::Test::PrefPatch;\nour \$VERSION = "1";\n1;\n},
    },
    'Bead-Test-PrefOff-1' => {
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::PrefOff", VERSION => "1");\n},
        'lib/Bead/Test/PrefOff.pm' => qq{package Bead::Test::PrefOff;\nour \$VERSION = "1";\n1;\n},
    },
);

my $mirror = $dir->child('mirror');
my $authors = $mirror->child('authors/id/L/LO/LOCAL');
$authors->mkpath;
my @rows;
for my $name (sort keys %dists) {
    my $files = $dists{$name};
    my $tar = Archive::Tar->new;
    $tar->add_data("$name/$_", $files->{$_}) for sort keys %$files;
    $tar->write($authors->child("$name.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
    (my $pkg = $name) =~ s/-1$//;
    $pkg =~ s/-/::/g;
    push @rows, [ $pkg, 1, "L/LO/LOCAL/$name.tar.gz" ];
}
my $index = "File: 02packages.details.txt\nLine-Count: " . @rows . "\n\n" . join("", map { sprintf "%-40s %s  %s\n", @$_ } @rows);
$mirror->child('modules')->mkpath;
gzip \$index => $mirror->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

my $prefs = $dir->child('cpan/prefs');
$prefs->mkpath;
$prefs->child('opts.yml')->spew(<<'YML');
---
comment: "a recipe for PrefOpts"
match:
  distribution: "^LOCAL/Bead-Test-PrefOpts-"
pl:
  args:
    - SEEN=pref
  env:
    BEAD_TEST_PREF: pl-env
test:
  commandline: "echo SKIPPING tests"
depends:
  requires:
    Bead::Test::PrefDep: 0
cpanconfig:
  make: gmake
YML
# as in brian d foy's Data-Match example: module and distribution, and a patch in patches_dir
$prefs->child('patch.yml')->spew(<<'YML');
---
match:
  module: "Bead::Test::PrefPatch"
  distribution: "^LOCAL/Bead-Test-PrefPatch-1.tar.gz"
patches:
  - Bead-Test-PrefPatch-1-LOCAL-01.patch
---
match:
  distribution: "^LOCAL/Bead-Test-PrefOff-"
disabled: 1
YML
$dir->child('cpan/patches')->mkpath;
$dir->child('cpan/patches/Bead-Test-PrefPatch-1-LOCAL-01.patch')->spew(<<'PATCH');
--- Bead-Test-PrefPatch-1.orig/Makefile.PL
+++ Bead-Test-PrefPatch-1/Makefile.PL
@@ -1,3 +1,3 @@
 use ExtUtils::MakeMaker;
-die "unpatched\n";
+# patched
 WriteMakefile(NAME => "Bead::Test::PrefPatch", VERSION => "1");
PATCH

my $none = $dir->child('no-prefs');
$none->mkpath;
my $with = sub { $ENV{BEAD_DISTROPREFS} = $_[0] ? "$prefs" : "$none" };
my $out = sub { $app->stdout . $app->stderr };

my $seen = sub {
    $app->cmd_ok($bead, "exec", "perl", "-MBead::Test::PrefOpts", "-e", 'print "$Bead::Test::PrefOpts::ARGS|$Bead::Test::PrefOpts::ENV"');
    $app->stdout;
};

$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Bead::Test::PrefOpts';
CF

$with->(0);
$app->cmd_ok($bead, "install");
is $seen->(), "|", "no prefs: a plain build";
unlike $out->(), qr/distroprefs/;

$with->(1);
$app->cmd_ok($bead, "install");
like $out->(), qr/Applying distroprefs opts\.yml\[0\] to Bead-Test-PrefOpts-1/, "says which document applies";
like $out->(), qr/a recipe for PrefOpts/, "prints its comment";
like $out->(), qr/distroprefs opts\.yml\[0\]: bead ignores cpanconfig/, "what bead doesn't do is reported";
is $seen->(), "SEEN=pref|pl-env", "pl.args and pl.env reach Makefile.PL: the plain build isn't reused";
$app->cmd_ok($bead, "exec", "perl", "-MBead::Test::PrefDep", "-e", "1");
my $snapshot = $dir->child('cpanfile.snapshot')->slurp;
like $snapshot, qr/^  Bead-Test-PrefDep-1$/m, "depends adds a requirement, which the snapshot has";
unlike $snapshot, qr/distroprefs|SEEN/, "the snapshot doesn't record the prefs";

$with->(0);
$app->cmd_ok($bead, "install");
is $seen->(), "|", "without the prefs: the plain build again, not the one made with them";

$with->(1);
$app->cmd_ok($bead, "install");
unlike $out->(), qr/installed Bead-Test-PrefOpts|Building Bead-Test-PrefOpts/i, "with them again: their build is reused";
is $seen->(), "SEEN=pref|pl-env";

# bead.toml's install.distroprefs, relative to its directory; BEAD_DISTROPREFS replaces it
{
    delete local $ENV{BEAD_DISTROPREFS};
    $app->write_file('bead.toml', "[install]\ndistroprefs = [\"cpan/prefs\"]\n");
    {
        local $ENV{BEAD_TRACE} = 1;
        $app->cmd_ok($bead, "install");
    }
    like $app->stderr, qr/^\[trace [^\]]*\] setting install\.distroprefs = \[\/\S+\/cpan\/prefs\] \(\S+bead\.toml:2\)$/m, "traced, made absolute";
    is $seen->(), "SEEN=pref|pl-env", "bead.toml's distroprefs apply";
    {
        local $ENV{BEAD_DISTROPREFS} = "$none";
        $app->cmd_ok($bead, "install");
        is $seen->(), "|", "BEAD_DISTROPREFS replaces bead.toml's";
    }
    $app->cmd($bead, "cpanm", "--mirror", "file://$mirror", "--mirror-only", "-L", "$dir/cpanm-toml", "Bead::Test::PrefOpts");
    isnt $app->exit_code, 0, "bead cpanm ignores bead.toml's distroprefs: the test fails";
    $dir->child('bead.toml')->remove;
}

# test.commandline "echo ...": the tests are skipped (bead cpanm runs them)
my @cpanm = ($bead, "cpanm", "--mirror", "file://$mirror", "--mirror-only", "-L", "$dir/cpanm-local");
$with->(0);
$app->cmd(@cpanm, "Bead::Test::PrefOpts");
isnt $app->exit_code, 0, "without the prefs its test fails";
$with->(1);
$app->cmd(@cpanm, "Bead::Test::PrefOpts");
is $app->exit_code, 0, "with them the tests are skipped" or diag $out->();

# a patch fixes a dist that doesn't build otherwise
$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Bead::Test::PrefPatch';
CF
$with->(0);
$app->cmd($bead, "install");
isnt $app->exit_code, 0, "unpatched, it doesn't configure";
$with->(1);
$app->cmd_ok($bead, "install");
like $out->(), qr/Applying distroprefs patch\.yml\[0\] to Bead-Test-PrefPatch-1/;
$app->cmd_ok($bead, "exec", "perl", "-MBead::Test::PrefPatch", "-e", "1");

# disabled: not even fetched
$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Bead::Test::PrefOff';
CF
$app->cmd($bead, "install");
isnt $app->exit_code, 0, "a disabled dist fails";
like $out->(), qr/Bead-Test-PrefOff-1 is disabled by distroprefs patch\.yml\[1\]/;

# BEAD_DISABLE=distroprefs turns them off
{
    local $ENV{BEAD_DISABLE} = "distroprefs";
    $app->cmd_ok($bead, "install");
}

# the project's committed vendor/prefs, with its patch in vendor/patches: read first, with no
# BEAD_DISTROPREFS at all
$with->(0);
$dir->child('vendor/prefs')->mkpath;
$dir->child('vendor/patches')->mkpath;
$dir->child('vendor/prefs/patch.yml')->spew($prefs->child('patch.yml')->slurp);
$dir->child('vendor/patches/Bead-Test-PrefPatch-1-LOCAL-01.patch')->spew($dir->child('cpan/patches/Bead-Test-PrefPatch-1-LOCAL-01.patch')->slurp);
$app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Bead::Test::PrefPatch';
CF
$dir->child('.bead')->remove_tree;
$dir->child('cpanfile.snapshot')->remove;
{
    local $ENV{BEAD_DISTROPREFS} = "";
    $app->cmd_ok($bead, "install");
    # only the patched build exists (unpatched, it doesn't configure): reusing it is the
    # recipe applying
    $app->cmd_ok($bead, "exec", "perl", "-MBead::Test::PrefPatch", "-e", "1");
    $app->write_cpanfile(<<"CF");
mirror 'file://$mirror';
requires 'Bead::Test::PrefOff';
CF
    $app->cmd($bead, "install");
    like $out->(), qr/Bead-Test-PrefOff-1 is disabled by distroprefs patch\.yml\[1\]/, "its disabled document too";
    $dir->child('vendor/prefs/old.dd')->spew("\$VAR1 = [];\n");
    $app->cmd($bead, "install");
    like $out->(), qr/bead reads only YAML distroprefs; skipping .*old\.dd/, "a Data::Dumper file is reported, not read";

    # a YAML file that doesn't parse stops the install, even when nothing is built
    $dir->child('vendor/prefs/broken.yml')->spew("---\nmatch: [unclosed\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0, "a broken recipe file is an error";
    like $app->stderr, qr{^error: distroprefs file \S+/vendor/prefs/broken\.yml can't be read: YAML: .*line \d+.*\nFix it, or move it out of the prefs directory\.$}m, "naming the file" or diag $app->stderr;
    $dir->child('vendor/prefs/broken.yml')->remove;
    $app->cmd($bead, "install");
    like $out->(), qr/Bead-Test-PrefOff-1 is disabled/, "without it, the install goes on as before";
}

# the project's recipes are for its own builds: bead lib, cpanm and cpm in the project's
# directory build the disabled dist as they would anywhere else
{
    local $ENV{BEAD_DISTROPREFS} = "";
    $dir->child('vendor/prefs/old.dd')->remove;
    my $lib = $dir->child('elsewhere');
    for my $cmd ([ "lib", "install", "-L", "$lib/lib", "--mirror", "file://$mirror" ],
                 [ "cpanm", "-L", "$lib/cpanm", "--mirror", "file://$mirror", "--mirror-only" ],
                 [ "cpm", "install", "-L", "$lib/cpm", "--resolver", "02packages,file://$mirror" ]) {
        $app->cmd($bead, @$cmd, "Bead::Test::PrefOff");
        is $app->exit_code, 0, "bead $cmd->[0]: installed" or diag $out->();
        unlike $out->(), qr/distroprefs/, "bead $cmd->[0]: no recipe applies";
    }
    $app->cmd($bead, "install");
    like $out->(), qr/Bead-Test-PrefOff-1 is disabled by distroprefs patch\.yml\[1\]/, "the project's install still follows them";

    # Carton and Carmel find the cpanfile from a subdirectory, walking up: the project's
    # recipes come with it
    $dir->child('sub')->mkpath;
    for my $front ("carmel", "carton") {
        $app->cmd_in_dir("sub", $bead, $front, "install");
        isnt $app->exit_code, 0, "bead $front install from a subdirectory: the disabled dist isn't built";
        like $out->(), qr/Bead-Test-PrefOff-1 is disabled by distroprefs patch\.yml\[1\]/, "bead $front install from a subdirectory follows vendor/prefs";
    }
}

done_testing;
