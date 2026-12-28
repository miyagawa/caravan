# caravan: install --frozen builds a dist the snapshot has no PAUSE path for (a cpanfile `url`
# to a file or a directory, a `git` repository) when the artifact repository doesn't have
# it, as it does a CPAN release. It said the snapshot's pin wasn't the build the cpanfile
# asks for (PER-150).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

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
dist('Fl-Dir', 'Caravan::Test::FlDir', '0.01');
my $ar = dist('Fl-Archive-0.02', 'Caravan::Test::FlArchive', '0.02');
system("tar", "-C", $ar->parent, "-czf", $dir->child("vendor/Fl-Archive-0.02.tar.gz"), "Fl-Archive-0.02") == 0 or die;
$ar->remove_tree;

$app->write_cpanfile(<<'EOF2');
requires 'Caravan::Test::FlDir', url => 'file:vendor/Fl-Dir';
requires 'Caravan::Test::FlArchive', url => 'file:vendor/Fl-Archive-0.02.tar.gz';
EOF2
$app->run_ok("install");
my $snap = $dir->child('cpanfile.snapshot')->slurp_raw;
like $snap, qr/pathname: *\n/, "the snapshot has no PAUSE path for them";

# a new machine: the project and its snapshot, and nothing built
$dir->child('.state')->remove_tree({ safe => 0 });
$dir->child('.caravan')->remove_tree({ safe => 0 });
$app->run("install", "--frozen");
is $app->exit_code, 0, "install --frozen builds them" or diag $app->stdout, $app->stderr;
$app->run("exec", "perl", "-MCaravan::Test::FlDir", "-MCaravan::Test::FlArchive", "-e", 'print "$Caravan::Test::FlDir::VERSION $Caravan::Test::FlArchive::VERSION"');
is $app->stdout, "0.01 0.02" or diag $app->stderr;
is $dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";

# the directory moved on to a version the snapshot doesn't pin
$dir->child('vendor/Fl-Dir/lib/Caravan/Test/FlDir.pm')->spew(qq{package Caravan::Test::FlDir;\nour \$VERSION = "0.05";\n1;\n});
my $t = time + 5;
utime $t, $t, $dir->child('vendor/Fl-Dir/lib/Caravan/Test/FlDir.pm')->stringify;
$app->run("install", "--frozen");
isnt $app->exit_code, 0, "--frozen refuses another version than the snapshot's";
like $app->stderr, qr{Caravan::Test::FlDir \(from file:\S*vendor/Fl-Dir\) isn't the build cpanfile\.snapshot pins};
is $dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";

done_testing;
