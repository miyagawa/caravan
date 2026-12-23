use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Copper::XT::Cpm;
use Path::Tiny;

my $cpanfile = Path::Tiny->tempfile;
$cpanfile->spew(<<'___');
mirror 'https://www.cpan.org/';
requires 'File::pushd';
___

my $r = cpm_install "--cpanfile", "$cpanfile";
is $r->exit, 0 or diag $r->err;
like $r->log, qr{Fetching https://www.cpan.org/\S+/File-pushd-}; # ported: was cpm's Resolved line

$r = cpm_install "--mirror", "https://cpan.metacpan.org", "--cpanfile", "$cpanfile";
is $r->exit, 0 or diag $r->err;
like $r->log, qr{Fetching https://cpan.metacpan.org/\S+/File-pushd-}; # ported: was cpm's Resolved line

my $snapshot = Path::Tiny->tempfile;
$snapshot->spew(<<'___');
# carton snapshot format: version 1.0
DISTRIBUTIONS
  File-pushd-1.016
    pathname: D/DA/DAGOLDEN/File-pushd-1.016.tar.gz
    provides:
      File::pushd 1.016
    requirements:
___

$r = cpm_install "--cpanfile", "$cpanfile", "--snapshot", $snapshot;
is $r->exit, 0 or diag $r->err;
like $r->log, qr{Fetching https://www.cpan.org/\S+/File-pushd-1\.016\.tar\.gz}; # ported: was cpm's Resolved line

done_testing;
