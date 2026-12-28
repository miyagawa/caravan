# caravan: a dist whose configure writes only MYMETA.yml (an old Module::Install or MakeMaker
# without CPAN::Meta's JSON) keeps its runtime requires: the artifact's blib/meta gets them
# as MYMETA.json, so the snapshot lists them, exec loads them, and cpm install places them
# as runtime deps, fresh and from the artifact. An artifact saved without that converted
# copy is read from its MYMETA.yml (PER-152).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use Path::Tiny ();


my $mirror = Path::Tiny->tempdir;
my $authors = $mirror->child('authors/id/Y/YA/YAML');
$authors->mkpath;

my $release = sub {
    my($name, $makefile, $pm) = @_;
    (my $pkg = $name) =~ s/-/::/g;
    (my $file = "lib/$pkg.pm") =~ s{::}{/}g;
    my $tar = Archive::Tar->new;
    $tar->add_data("$name-1/Makefile.PL", $makefile);
    $tar->add_data("$name-1/$file", $pm);
    $tar->write($authors->child("$name-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
    return [ $pkg, "Y/YA/YAML/$name-1.tar.gz" ];
};

my $dep = $release->('Caravan-Test-YamlDep', qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::YamlDep", VERSION => "1");\n},
    qq{package Caravan::Test::YamlDep;\nour \$VERSION = "1";\n1;\n});
# MakeMaker's Makefile, then MYMETA.yml in place of its MYMETA pair (no prereqs in the
# Makefile, so only the YAML says what it needs)
my $main = $release->('Caravan-Test-YamlOnly', <<'MAKEFILE', qq{package Caravan::Test::YamlOnly;\nour \$VERSION = "1";\nuse Caravan::Test::YamlDep;\n1;\n});
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Caravan::Test::YamlOnly", VERSION => "1", NO_MYMETA => 1);
unlink "MYMETA.json";
open my $out, ">", "MYMETA.yml" or die $!;
print $out <<'YAML';
---
name: Caravan-Test-YamlOnly
version: '1'
requires:
  Caravan::Test::YamlDep: 0
meta-spec:
  version: '1.4'
YAML
close $out;
MAKEFILE

my $rows = join "", map { sprintf "%-40s %s  %s\n", $_->[0], 1, $_->[1] } $dep, $main;
$mirror->child('modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 2\n\n$rows";
gzip \$text => $mirror->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

my $app = cli(clean => 1);
$app->write_cpanfile("mirror 'file://$mirror';\nrequires 'Caravan::Test::YamlOnly';\n");

$app->run_ok("install");
# the artifact: the build dir with blib/meta/install.json
my($built) = grep { $_->basename eq 'Caravan-Test-YamlOnly-1' && $_->child('blib/meta/install.json')->exists }
    map { Path::Tiny::path($_) } sort keys %{ $app->dir->child('.state/caravan-home')->visit(sub { $_[1]{$_} = 1 if $_->is_dir }, { recurse => 1 }) };
ok $built && $built->child('MYMETA.yml')->exists, "the artifact keeps the configure's MYMETA.yml";
ok $built && $built->child('blib/meta/MYMETA.json')->exists, "and its blib/meta has it as MYMETA.json";
like $app->dir->child('cpanfile.snapshot')->slurp, qr{Caravan-Test-YamlOnly-1\n.*?requirements:\n(?:.*\n)*?\s+Caravan::Test::YamlDep 0}s, "the snapshot has its runtime requires";
$app->run_ok("exec", "--", "perl", "-MCaravan::Test::YamlOnly", "-e", "1");

subtest 'an artifact saved without the converted MYMETA.json' => sub {
    $built->child('blib/meta/MYMETA.json')->remove;
    $app->dir->child('cpanfile.snapshot')->remove;
    $app->dir->child('local')->remove_tree({ safe => 0 });
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr{Caravan::Test::YamlDep 0}, "the snapshot has its requires from MYMETA.yml";
    $app->run_ok("exec", "--", "perl", "-MCaravan::Test::YamlOnly", "-e", "1");
};

subtest 'caravan lib install' => sub {
    my $cpm = cli(clean => 1);
    for my $lib (qw(fresh reused)) {
        $cpm->run_ok("lib", "install", "--default-index", "file://$mirror", "-L", $lib, "Caravan::Test::YamlOnly");
        ok $cpm->dir->child("$lib/lib/perl5/Caravan/Test/YamlDep.pm")->exists, "$lib: the runtime dep is installed"
            or diag $cpm->stderr;
    }
};

done_testing;
