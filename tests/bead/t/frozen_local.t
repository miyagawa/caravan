# bead: install --frozen builds a dist the snapshot has no PAUSE path for (a cpanfile `url`
# to a file or a directory, a `git` repository) when the artifact repository doesn't have
# it, as it does a CPAN release. It said the snapshot's pin wasn't the build the cpanfile
# asks for (PER-150).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

sub dist {
    my ($name, $module, $version) = @_;
    my $root = $dir->child("vendor/$name");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $root->child($path)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $root->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    $root;
}
dist('Fl-Dir', 'Bead::Test::FlDir', '0.01');
my $ar = dist('Fl-Archive-0.02', 'Bead::Test::FlArchive', '0.02');
system("tar", "-C", $ar->parent, "-czf", $dir->child("vendor/Fl-Archive-0.02.tar.gz"), "Fl-Archive-0.02") == 0 or die;
$ar->remove_tree;

$app->write_cpanfile(<<'EOF2');
requires 'Bead::Test::FlDir', url => 'file:vendor/Fl-Dir';
requires 'Bead::Test::FlArchive', url => 'file:vendor/Fl-Archive-0.02.tar.gz';
EOF2
$app->cmd_ok($bead, "install");
my $snap = $dir->child('cpanfile.snapshot')->slurp_raw;
like $snap, qr/pathname: *\n/, "the snapshot has no PAUSE path for them";

# a new machine: the project and its snapshot, and nothing built
$dir->child('.state')->remove_tree({ safe => 0 });
$dir->child('.bead')->remove_tree({ safe => 0 });
$app->cmd($bead, "install", "--frozen");
is $app->exit_code, 0, "install --frozen builds them" or diag $app->stdout, $app->stderr;
$app->cmd($bead, "exec", "perl", "-MBead::Test::FlDir", "-MBead::Test::FlArchive", "-e", 'print "$Bead::Test::FlDir::VERSION $Bead::Test::FlArchive::VERSION"');
is $app->stdout, "0.01 0.02" or diag $app->stderr;
is $dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";

# the directory moved on to a version the snapshot doesn't pin
$dir->child('vendor/Fl-Dir/lib/Bead/Test/FlDir.pm')->spew(qq{package Bead::Test::FlDir;\nour \$VERSION = "0.05";\n1;\n});
my $t = time + 5;
utime $t, $t, $dir->child('vendor/Fl-Dir/lib/Bead/Test/FlDir.pm')->stringify;
$app->cmd($bead, "install", "--frozen");
isnt $app->exit_code, 0, "--frozen refuses another version than the snapshot's";
like $app->stderr, qr{Bead::Test::FlDir \(from file:\S*vendor/Fl-Dir\) isn't the build cpanfile\.snapshot pins};
is $dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";

done_testing;
