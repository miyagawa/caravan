# copper: cpanfile `git => URL, ref => REF` builds that commit into the store.
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();
plan skip_all => "no git" unless `git --version` =~ /git/;

my $app = cli();

# a dist in a git repo: v1 tagged, then a v2 commit
my $repo = $app->dir->child('Gt-Dist.git');
$repo->child('lib/Copper/XT')->mkpath;
$repo->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Copper::XT::Gt", VERSION_FROM => "lib/Copper/XT/Gt.pm");\n});
my $pm = $repo->child('lib/Copper/XT/Gt.pm');
$pm->spew(qq{package Copper::XT::Gt;\nour \$VERSION = "1";\n1;\n});
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 or die;
system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 && system(@git, "tag", "v1") == 0 or die;
$pm->spew(qq{package Copper::XT::Gt;\nour \$VERSION = "2";\n1;\n});
system(@git, "commit", "-qam", "two") == 0 or die;

$app->write_cpanfile(<<"EOF");
requires 'Copper::XT::Gt', git => 'file://$repo', ref => 'v1';
EOF
$app->run_ok("install");
$app->run_ok("exec", "perl", "-MCopper::XT::Gt", "-e", 'print $Copper::XT::Gt::VERSION');
is $app->stdout, "1", "the ref's version";
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Copper::XT::Gt 1/;

done_testing;
